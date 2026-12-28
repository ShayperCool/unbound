using System;
using System.Collections.Generic;
using System.Reflection;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;
using Xunit;
using Object = UnityEngine.Object;

namespace Unbound.Tests
{
    /// <summary>Verifies automatic skybox ambient probe scheduling for scenes without
    /// LightingDataAsset (legacy <c>m_GIWorkflowMode: 0</c> with a <c>LightingSettings</c>
    /// asset or <c>m_BakeOnSceneLoad: 1</c>) and its negative controls.</summary>
    [Collection("RenderSettings state")]
    public class AutoSkyboxAmbientProbeTests : IDisposable
    {
        readonly ColorSpace m_PrevColorSpace;
        readonly Material m_PrevSkybox;
        readonly AmbientMode m_PrevAmbientMode;
        readonly DefaultReflectionMode m_PrevReflectionMode;
        readonly int m_PrevReflectionResolution;
        readonly Texture m_PrevCustomReflection;
        readonly bool m_PrevAndroidPlayer;
        readonly bool m_PrevAmbientBaking;
        readonly bool m_PrevReflectionBaking;
        readonly bool m_PrevInDrawingFrame;
        readonly bool m_PrevInSkyRender;
        readonly Material m_SkyMaterial;

        public AutoSkyboxAmbientProbeTests()
        {
            m_PrevColorSpace = QualitySettings.s_ColorSpace;
            m_PrevSkybox = RenderSettings.skybox;
            m_PrevAmbientMode = RenderSettings.ambientMode;
            m_PrevReflectionMode = RenderSettings.defaultReflectionMode;
            m_PrevReflectionResolution = RenderSettings.defaultReflectionResolution;
            m_PrevCustomReflection = RenderSettings.customReflectionTexture;
            m_PrevAndroidPlayer = ProjectInfo.IsAndroidPlayer;
            m_PrevAmbientBaking = SupportedRenderingFeatures.active.ambientProbeBaking;
            m_PrevReflectionBaking = SupportedRenderingFeatures.active.defaultReflectionProbeBaking;
            m_PrevInDrawingFrame = FrameBuilder.InDrawingFrame;
            m_PrevInSkyRender = DynamicGI.InSkyRender;
            FrameBuilder.InDrawingFrame = false;
            DynamicGI.InSkyRender = false;
            m_SkyMaterial = new Material();
        }

        public void Dispose()
        {
            RenderSettings.s_BakeAutoSkyboxProbeForTests = null;
            RenderSettings.s_BakeAutoSkyboxReflectionForTests = null;
            LightingGlobals.s_AutoSkyboxSunOverride = null;
            FrameBuilder.InDrawingFrame = m_PrevInDrawingFrame;
            DynamicGI.InSkyRender = m_PrevInSkyRender;
            QualitySettings.s_ColorSpace = m_PrevColorSpace;
            ProjectInfo.IsAndroidPlayer = m_PrevAndroidPlayer;
            SupportedRenderingFeatures.active.ambientProbeBaking = m_PrevAmbientBaking;
            SupportedRenderingFeatures.active.defaultReflectionProbeBaking = m_PrevReflectionBaking;
            RenderSettings.skybox = m_PrevSkybox;
            RenderSettings.ambientMode = m_PrevAmbientMode;
            RenderSettings.defaultReflectionMode = m_PrevReflectionMode;
            RenderSettings.defaultReflectionResolution = m_PrevReflectionResolution;
            RenderSettings.customReflectionTexture = m_PrevCustomReflection;
            RenderSettings.ClearDomainState();
            if (m_SkyMaterial != null) Object.DestroyImmediate(m_SkyMaterial);
        }

        void ApplySceneLighting(
            SceneData scene,
            AmbientMode ambientMode,
            bool hasSkybox,
            int lightmapSettingsVersion,
            int lightmapGiWorkflowMode,
            int bakeOnSceneLoad,
            int? lightingSettingsGiWorkflowMode,
            DefaultReflectionMode reflectionMode = DefaultReflectionMode.Skybox,
            int reflectionResolution = 128,
            int lightingSettingsVersion = 6,
            string lightingDataAssetRef = "{fileID: 0}",
            bool includeSerializedZeroAmbientProbe = false,
            Light serializedSun = null,
            bool bindNamedSun = false,
            bool? firstOverride = true)
        {
            var file = new LoadedFile { Path = scene.Path };
            const long skyFileId = 1001;
            const long lsFileId = 2001;
            const long sunFileId = 3001;
            if (hasSkybox) file.Objects[skyFileId] = m_SkyMaterial;
            if (serializedSun != null) file.Objects[sunFileId] = serializedSun;

            if (lightingSettingsGiWorkflowMode.HasValue)
            {
                var ls = new LightingSettings();
                var lsDoc = UnityYaml.Parse(
                    $"%YAML 1.1\n--- !u!850595691 &{lsFileId}\nLightingSettings:\n  serializedVersion: {lightingSettingsVersion}\n  m_GIWorkflowMode: {lightingSettingsGiWorkflowMode.Value}\n")[0];
                ls.ReadSerialized(lsDoc.Body, file);
                file.Objects[lsFileId] = ls;
            }

            string skyRef = hasSkybox ? $"{{fileID: {skyFileId}}}" : "{fileID: 0}";
            string lsRef = lightingSettingsGiWorkflowMode.HasValue ? $"{{fileID: {lsFileId}}}" : "{fileID: 0}";
            string sunRef = serializedSun != null && bindNamedSun ? $"{{fileID: {sunFileId}}}" : "{fileID: 0}";
            string ambientProbeBlock = "";
            if (includeSerializedZeroAmbientProbe)
            {
                var sb = new System.Text.StringBuilder("  m_AmbientProbe:\n");
                for (int k = 0; k < 27; k++)
                    sb.Append($"    sh[{k,2}]: 0\n");
                ambientProbeBlock = sb.ToString();
            }

            var rsDoc = UnityYaml.Parse(
                $"%YAML 1.1\n--- !u!104 &104\nRenderSettings:\n  serializedVersion: 10\n  m_AmbientMode: {(int)ambientMode}\n  m_DefaultReflectionMode: {(int)reflectionMode}\n  m_DefaultReflectionResolution: {reflectionResolution}\n  m_SkyboxMaterial: {skyRef}\n  m_Sun: {sunRef}\n{ambientProbeBlock}")[0];
            var lmDoc = UnityYaml.Parse(
                $"%YAML 1.1\n--- !u!157 &157\nLightmapSettings:\n  serializedVersion: {lightmapSettingsVersion}\n  m_GIWorkflowMode: {lightmapGiWorkflowMode}\n  m_BakeOnSceneLoad: {bakeOnSceneLoad}\n  m_LightingDataAsset: {lightingDataAssetRef}\n  m_LightingSettings: {lsRef}\n")[0];

            SceneSettings.Apply(rsDoc, file, scene, firstOverride: firstOverride);
            SceneSettings.Apply(lmDoc, file, scene, firstOverride: firstOverride);
        }

        [Fact]
        public void LegacyAutoGenerateWithLightingSettingsSchedulesAutoSkyboxProbeInStandaloneAndEditorOpen()
        {
            QualitySettings.s_ColorSpace = ColorSpace.Gamma;
            SupportedRenderingFeatures.active.ambientProbeBaking = true;

            var scene = SceneManager.CreateScene("LegacyAutoGamma");
            var data = scene.Data;
            data.Path = "Assets/LegacyAutoGamma.unity";
            SceneManager.SetActiveScene(scene);
            try
            {
                // Standalone player (Gamma, legacy v12 m_GIWorkflowMode: 0 + LightingSettings m_GIWorkflowMode: 0): scheduled.
                ProjectInfo.IsAndroidPlayer = true;
                data.OpenedInEditor = false;
                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0, lightingSettingsGiWorkflowMode: 0);
                Assert.True(RenderSettings.HasPendingAutoSkyboxProbe);

                // Control: explicit ambientProbe assignment cancels pending auto-bake.
                RenderSettings.ambientProbe = new SphericalHarmonicsL2();
                Assert.False(RenderSettings.HasPendingAutoSkyboxProbe);

                // Editor opened scene: scheduled.
                ProjectInfo.IsAndroidPlayer = false;
                data.OpenedInEditor = true;
                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0, lightingSettingsGiWorkflowMode: 0);
                Assert.True(RenderSettings.HasPendingAutoSkyboxProbe);

                // Control: Editor runtime-loaded scene (not OpenedInEditor) is NOT auto-baked.
                ProjectInfo.IsAndroidPlayer = false;
                data.OpenedInEditor = false;
                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0, lightingSettingsGiWorkflowMode: 0);
                Assert.False(RenderSettings.HasPendingAutoSkyboxProbe);

                // Control: legacy scene with null m_LightingSettings (e.g. LegacyAuto without LightingSettings) is NOT auto-baked.
                ProjectInfo.IsAndroidPlayer = true;
                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0, lightingSettingsGiWorkflowMode: null);
                Assert.False(RenderSettings.HasPendingAutoSkyboxProbe);

                // Control: manual LightingSettings (m_GIWorkflowMode: 1) without m_BakeOnSceneLoad is NOT auto-baked.
                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0, lightingSettingsGiWorkflowMode: 1);
                Assert.False(RenderSettings.HasPendingAutoSkyboxProbe);

                // Non-Skybox ambient modes (Flat/Trilight) ALSO schedule auto-bake of the skybox
                // ambient probe when auto-environment is requested (measured on Unity 6000.0.71f1:
                // both unity_IndirectSpecColor and AmbientMode.Custom read the auto-baked probe).
                ApplySceneLighting(data, AmbientMode.Flat, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0, lightingSettingsGiWorkflowMode: 0);
                Assert.True(RenderSettings.HasPendingAutoSkyboxProbe);

                // Control: disabled ambientProbeBaking suppresses scheduling even with a skybox.
                SupportedRenderingFeatures.active.ambientProbeBaking = false;
                ApplySceneLighting(data, AmbientMode.Flat, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0, lightingSettingsGiWorkflowMode: 0);
                Assert.False(RenderSettings.HasPendingAutoSkyboxProbe);
                SupportedRenderingFeatures.active.ambientProbeBaking = true;

                // Control: missing skybox material is NOT auto-baked.
                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: false,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0, lightingSettingsGiWorkflowMode: 0);
                Assert.False(RenderSettings.HasPendingAutoSkyboxProbe);

                // Control: m_BakeOnSceneLoad: 1 schedules auto-bake in standalone player even for v13 scenes.
                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 13, lightmapGiWorkflowMode: 1, bakeOnSceneLoad: 1, lightingSettingsGiWorkflowMode: 1);
                Assert.True(RenderSettings.HasPendingAutoSkyboxProbe);
            }
            finally
            {
                RealtimeGI.SceneUnloaded(data.Handle.Value);
                SceneManagerInternal.Close(data, remove: true);
            }
        }

        [Fact]
        public void StandaloneDefaultSkyboxMaterialUsesProceduralShaderAndDefaults()
        {
            const BindingFlags privateStatic = BindingFlags.NonPublic | BindingFlags.Static;
            var publicShaders = (Dictionary<string, Shader>)typeof(Shader).GetField("s_ByName", privateStatic).GetValue(null);
            var builtinShaders = (Dictionary<string, Shader>)typeof(BuiltinShaders).GetField("s_Shaders", privateStatic).GetValue(null);
            bool hadPubSky = publicShaders.TryGetValue("Skybox/Procedural", out var prevPubSky);
            bool hadPubStd = publicShaders.TryGetValue("Standard", out var prevPubStd);
            bool hadBiSky = builtinShaders.TryGetValue("Skybox/Procedural", out var prevBiSky);
            bool hadBiStd = builtinShaders.TryGetValue("Standard", out var prevBiStd);

            ProjectInfo.IsAndroidPlayer = true;
            bool hadSky = BuiltinShaders.ExtraNames.TryGetValue(106L, out var prevSkyName);
            bool hadSkyCls = BuiltinObjects.ExtraClasses.TryGetValue(106L, out var prevSkyCls);
            bool hadStd = BuiltinShaders.ExtraNames.TryGetValue(46L, out var prevStdName);
            bool hadStdCls = BuiltinObjects.ExtraClasses.TryGetValue(46L, out var prevStdCls);
            BuiltinShaders.ExtraNames[106L] = "Skybox/Procedural";
            BuiltinObjects.ExtraClasses[106L] = 48;
            BuiltinShaders.ExtraNames[46L] = "Standard";
            BuiltinObjects.ExtraClasses[46L] = 48;
            publicShaders.Remove("Skybox/Procedural");
            publicShaders.Remove("Standard");
            builtinShaders.Remove("Skybox/Procedural");
            builtinShaders.Remove("Standard");
            BuiltinSpriteData.ClearStandaloneMaterialCache();
            try
            {
                var sky = BuiltinSpriteData.LoadMaterial(BuiltinShaders.ExtraGuid, 10304L, "Default-Skybox");
                Assert.NotNull(sky);
                Assert.Equal("Default-Skybox", sky.name);
                Assert.NotNull(sky.shader);
                Assert.Equal("Skybox/Procedural", sky.shader.name);
                Assert.True(sky.IsKeywordEnabled("_SUNDISK_SIMPLE"));
                Assert.False(sky.IsKeywordEnabled("_SUNDISK_HIGH_QUALITY"));
                Assert.False(sky.IsKeywordEnabled("_SUNDISK_NONE"));
                Assert.Equal(1f, sky.GetFloat("_SunDisk"));
                Assert.Equal(0.04f, sky.GetFloat("_SunSize"));
                Assert.Equal(5f, sky.GetFloat("_SunSizeConvergence"));
                Assert.Equal(1f, sky.GetFloat("_AtmosphereThickness"));
                Assert.Equal(1.3f, sky.GetFloat("_Exposure"));
                Assert.Equal(new Color(0.5f, 0.5f, 0.5f, 1f), sky.GetColor("_SkyTint"));
                Assert.Equal(new Color(0.369f, 0.349f, 0.341f, 1f), sky.GetColor("_GroundColor"));

                // Control: Default-Material still resolves to Standard.
                var std = BuiltinSpriteData.LoadMaterial(BuiltinShaders.ExtraGuid, 10303L, "Default-Material");
                Assert.NotNull(std);
                Assert.NotNull(std.shader);
                Assert.Equal("Standard", std.shader.name);

                // Control: when Skybox/Procedural declares [KeywordEnum(None, Simple, High Quality)] _SunDisk = 2
                // (enabling _SUNDISK_HIGH_QUALITY by default on new Material(shader)), Default-Skybox clears the
                // default enum keyword so only _SUNDISK_SIMPLE remains enabled.
                BuiltinSpriteData.ClearStandaloneMaterialCache();
                var procedural = Shader.Create("Skybox/Procedural", 106);
                procedural.m_Properties.Add(new ShaderPropertyInfo
                {
                    Name = "_SunDisk",
                    Type = ShaderPropertyType.Float,
                    DefaultValue = new Vector4(2f, 0f, 0f, 0f),
                    Attributes = new[] { "KeywordEnum(None, Simple, High Quality)" },
                });
                publicShaders["Skybox/Procedural"] = procedural;
                var rawMat = new Material(procedural);
                Assert.True(rawMat.IsKeywordEnabled("_SUNDISK_HIGH_QUALITY"));
                Object.DestroyImmediate(rawMat);

                var skyWithProp = BuiltinSpriteData.LoadMaterial(BuiltinShaders.ExtraGuid, 10304L, "Default-Skybox");
                Assert.True(skyWithProp.IsKeywordEnabled("_SUNDISK_SIMPLE"));
                Assert.False(skyWithProp.IsKeywordEnabled("_SUNDISK_HIGH_QUALITY"));
                Assert.False(skyWithProp.IsKeywordEnabled("_SUNDISK_NONE"));
                Assert.Equal(new[] { "_SUNDISK_SIMPLE" }, skyWithProp.shaderKeywords);
            }
            finally
            {
                BuiltinSpriteData.ClearStandaloneMaterialCache();
                if (hadPubSky) publicShaders["Skybox/Procedural"] = prevPubSky; else publicShaders.Remove("Skybox/Procedural");
                if (hadPubStd) publicShaders["Standard"] = prevPubStd; else publicShaders.Remove("Standard");
                if (hadBiSky) builtinShaders["Skybox/Procedural"] = prevBiSky; else builtinShaders.Remove("Skybox/Procedural");
                if (hadBiStd) builtinShaders["Standard"] = prevBiStd; else builtinShaders.Remove("Standard");
                if (hadSky) BuiltinShaders.ExtraNames[106L] = prevSkyName; else BuiltinShaders.ExtraNames.Remove(106L);
                if (hadSkyCls) BuiltinObjects.ExtraClasses[106L] = prevSkyCls; else BuiltinObjects.ExtraClasses.Remove(106L);
                if (hadStd) BuiltinShaders.ExtraNames[46L] = prevStdName; else BuiltinShaders.ExtraNames.Remove(46L);
                if (hadStdCls) BuiltinObjects.ExtraClasses[46L] = prevStdCls; else BuiltinObjects.ExtraClasses.Remove(46L);
            }
        }

        [Fact]
        public void LegacyAutoGenerateSchedulesAndResolvesDefaultSkyboxReflectionIndependentlyOfAmbientMode()
        {
            QualitySettings.s_ColorSpace = ColorSpace.Gamma;
            SupportedRenderingFeatures.active.ambientProbeBaking = true;
            SupportedRenderingFeatures.active.defaultReflectionProbeBaking = true;

            var scene = SceneManager.CreateScene("LegacyAutoReflectionGamma");
            var data = scene.Data;
            data.Path = "Assets/LegacyAutoReflectionGamma.unity";
            SceneManager.SetActiveScene(scene);
            var created = new List<Cubemap>();
            int bakeCalls = 0;
            int lastSize = 0;
            bool lastGamma = false;
            RenderSettings.s_BakeAutoSkyboxReflectionForTests = (size, gamma) =>
            {
                bakeCalls++;
                lastSize = size;
                lastGamma = gamma;
                var cube = new Cubemap(size, TextureFormat.RGBAHalf, true) { name = "ReflectionProbe-0" };
                created.Add(cube);
                return cube;
            };
            try
            {
                // Standalone Gamma scene with AmbientMode.Trilight + DefaultReflectionMode.Skybox:
                // both ambient probe (for unity_IndirectSpecColor / AmbientMode.Custom) and default
                // skybox reflection are scheduled (measured on Unity 6000.0.71f1).
                ProjectInfo.IsAndroidPlayer = true;
                data.OpenedInEditor = false;
                ApplySceneLighting(data, AmbientMode.Trilight, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, reflectionMode: DefaultReflectionMode.Skybox,
                    reflectionResolution: 64);
                Assert.True(RenderSettings.HasPendingAutoSkyboxProbe);
                Assert.True(RenderSettings.HasPendingAutoSkyboxReflection);

                // Reading ReflectionProbe.defaultTexture lazily resolves and caches the reflection cubemap.
                var resolved = ReflectionProbe.defaultTexture;
                Assert.False(RenderSettings.HasPendingAutoSkyboxReflection);
                Assert.Equal(1, bakeCalls);
                Assert.Equal(64, lastSize);
                Assert.True(lastGamma);
                Assert.Same(created[0], resolved);
                Assert.NotSame(ReflectionProbe.Black, resolved);

                // Re-applying identical scene settings reuses the cached cubemap without re-baking.
                ApplySceneLighting(data, AmbientMode.Trilight, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, reflectionMode: DefaultReflectionMode.Skybox,
                    reflectionResolution: 64);
                Assert.True(RenderSettings.HasPendingAutoSkyboxReflection);
                var cached = ReflectionProbe.defaultTexture;
                Assert.Equal(1, bakeCalls);
                Assert.Same(created[0], cached);

                // Switching to Linear color space invalidates cache key and passes gamma=false.
                QualitySettings.s_ColorSpace = ColorSpace.Linear;
                ApplySceneLighting(data, AmbientMode.Trilight, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, reflectionMode: DefaultReflectionMode.Skybox,
                    reflectionResolution: 64);
                var linearCube = ReflectionProbe.defaultTexture;
                Assert.Equal(2, bakeCalls);
                Assert.False(lastGamma);
                Assert.Same(created[1], linearCube);

                // Negative controls: Custom reflection mode, disabled feature, missing skybox, manual workflow.
                ApplySceneLighting(data, AmbientMode.Trilight, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, reflectionMode: DefaultReflectionMode.Custom);
                Assert.False(RenderSettings.HasPendingAutoSkyboxReflection);

                SupportedRenderingFeatures.active.defaultReflectionProbeBaking = false;
                ApplySceneLighting(data, AmbientMode.Trilight, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, reflectionMode: DefaultReflectionMode.Skybox);
                Assert.False(RenderSettings.HasPendingAutoSkyboxReflection);
                SupportedRenderingFeatures.active.defaultReflectionProbeBaking = true;

                ApplySceneLighting(data, AmbientMode.Trilight, hasSkybox: false,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, reflectionMode: DefaultReflectionMode.Skybox);
                Assert.False(RenderSettings.HasPendingAutoSkyboxReflection);

                ApplySceneLighting(data, AmbientMode.Trilight, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 1, reflectionMode: DefaultReflectionMode.Skybox);
                Assert.False(RenderSettings.HasPendingAutoSkyboxReflection);

                // Control: legacy v12 scene with LightmapSettings m_GIWorkflowMode: 1 but LightingSettings
                // m_GIWorkflowMode: 0 migrates from LightingSettings and schedules auto-bake.
                ApplySceneLighting(data, AmbientMode.Trilight, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 1, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, reflectionMode: DefaultReflectionMode.Skybox);
                Assert.True(RenderSettings.HasPendingAutoSkyboxReflection);

                // Control: legacy v11 scene with LightmapSettings m_GIWorkflowMode: 0 and NO LightingSettings
                // asset migrates directly and schedules auto-bake; v11 m_GIWorkflowMode: 1 does not.
                ApplySceneLighting(data, AmbientMode.Trilight, hasSkybox: true,
                    lightmapSettingsVersion: 11, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: null, reflectionMode: DefaultReflectionMode.Skybox);
                Assert.True(RenderSettings.HasPendingAutoSkyboxReflection);

                ApplySceneLighting(data, AmbientMode.Trilight, hasSkybox: true,
                    lightmapSettingsVersion: 11, lightmapGiWorkflowMode: 1, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: null, reflectionMode: DefaultReflectionMode.Skybox);
                Assert.False(RenderSettings.HasPendingAutoSkyboxReflection);

                // Control: explicit LightingDataAsset suppresses auto-environment scheduling.
                var lmWithData = UnityYaml.Parse(
                    "%YAML 1.1\n--- !u!157 &157\nLightmapSettings:\n  serializedVersion: 13\n  m_BakeOnSceneLoad: 1\n  m_LightingDataAsset: {fileID: 20201, guid: 0000000000000000f000000000000000, type: 0}\n")[0];
                Assert.False(SceneSettings.AsksAutoEnvironment(
                    lmWithData.Body, lmWithData.Body.Ref("m_LightingDataAsset"), null));

                // Control: Custom reflection mode with null customReflectionTexture returns Black even
                // when s_BakedReflection is populated; assigning customReflectionTexture returns it.
                var customCube = new Cubemap(4, TextureFormat.RGBA32, false) { name = "CustomOverrideCube" };
                created.Add(customCube);
                RenderSettings.s_BakedReflection = created[0];
                RenderSettings.defaultReflectionMode = DefaultReflectionMode.Custom;
                RenderSettings.customReflectionTexture = null;
                Assert.Same(ReflectionProbe.Black, ReflectionProbe.defaultTexture);
                RenderSettings.customReflectionTexture = customCube;
                Assert.Same(customCube, ReflectionProbe.defaultTexture);
                RenderSettings.customReflectionTexture = null;
                RenderSettings.defaultReflectionMode = DefaultReflectionMode.Skybox;

                // Control: broken/failing skybox reflection bake falls back cleanly to ReflectionProbe.Black
                // without throwing or looping infinitely.
                int failCalls = 0;
                RenderSettings.s_BakeAutoSkyboxReflectionForTests = (_, _) =>
                {
                    failCalls++;
                    throw new InvalidOperationException("simulated broken skybox");
                };
                ApplySceneLighting(data, AmbientMode.Trilight, hasSkybox: true,
                    lightmapSettingsVersion: 13, lightmapGiWorkflowMode: 1, bakeOnSceneLoad: 1,
                    lightingSettingsGiWorkflowMode: 1, reflectionMode: DefaultReflectionMode.Skybox);
                Assert.True(RenderSettings.HasPendingAutoSkyboxReflection);
                Assert.Same(ReflectionProbe.Black, ReflectionProbe.defaultTexture);
                Assert.False(RenderSettings.HasPendingAutoSkyboxReflection);
                Assert.Equal(1, failCalls);
                Assert.Same(ReflectionProbe.Black, ReflectionProbe.defaultTexture);
                Assert.Equal(1, failCalls);

                // m_BakeOnSceneLoad: 1 schedules reflection even for v13 scenes.
                ApplySceneLighting(data, AmbientMode.Flat, hasSkybox: true,
                    lightmapSettingsVersion: 13, lightmapGiWorkflowMode: 1, bakeOnSceneLoad: 1,
                    lightingSettingsGiWorkflowMode: 1, reflectionMode: DefaultReflectionMode.Skybox);
                Assert.True(RenderSettings.HasPendingAutoSkyboxReflection);
            }
            finally
            {
                RenderSettings.s_BakeAutoSkyboxReflectionForTests = null;
                RealtimeGI.SceneUnloaded(data.Handle.Value);
                SceneManagerInternal.Close(data, remove: true);
                foreach (var c in created)
                    if (c != null && !c.m_Destroyed) Object.DestroyImmediate(c);
            }
        }

        [Fact]
        public void DefaultSkyboxReflectionGuardsReentrancyEnvironmentProbeResolutionAndMultiSceneLifecycle()
        {
            QualitySettings.s_ColorSpace = ColorSpace.Linear;
            SupportedRenderingFeatures.active.ambientProbeBaking = true;
            SupportedRenderingFeatures.active.defaultReflectionProbeBaking = true;
            ProjectInfo.IsAndroidPlayer = true;

            var sceneA = SceneManager.CreateScene("AutoReflSceneA");
            var dataA = sceneA.Data;
            dataA.Path = "Assets/AutoReflSceneA.unity";
            var sceneB = SceneManager.CreateScene("AutoReflSceneB");
            var dataB = sceneB.Data;
            dataB.Path = "Assets/AutoReflSceneB.unity";
            SceneManager.SetActiveScene(sceneA);

            var created = new List<Cubemap>();
            var sizes = new List<int>();
            RenderSettings.s_BakeAutoSkyboxReflectionForTests = (size, _) =>
            {
                sizes.Add(size);
                var cube = new Cubemap(size, TextureFormat.RGBAHalf, true) { name = $"ReflectionProbe-{sizes.Count}" };
                created.Add(cube);
                return cube;
            };
            bool prevDrawing = FrameBuilder.InDrawingFrame;
            bool prevSkyRender = DynamicGI.InSkyRender;
            try
            {
                // 1. InDrawingFrame and DynamicGI.InSkyRender both suppress re-entrant auto-bake.
                ApplySceneLighting(dataA, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, reflectionMode: DefaultReflectionMode.Skybox,
                    reflectionResolution: 30);
                Assert.True(RenderSettings.HasPendingAutoSkyboxReflection);

                FrameBuilder.InDrawingFrame = true;
                Assert.Same(ReflectionProbe.Black, ReflectionProbe.defaultTexture);
                Assert.True(RenderSettings.HasPendingAutoSkyboxReflection);
                Assert.Empty(sizes);
                FrameBuilder.InDrawingFrame = false;

                DynamicGI.InSkyRender = true;
                Assert.Same(ReflectionProbe.Black, ReflectionProbe.defaultTexture);
                Assert.True(RenderSettings.HasPendingAutoSkyboxReflection);
                Assert.Empty(sizes);
                DynamicGI.InSkyRender = false;

                // 2. SetEnvironmentProbe (DynamicGI.UpdateEnvironment) clears pending ambient probe
                //    but MUST NOT cancel pending default skybox reflection baking.
                RenderSettings.SetEnvironmentProbe(new SphericalHarmonicsL2());
                Assert.False(RenderSettings.HasPendingAutoSkyboxProbe);
                Assert.True(RenderSettings.HasPendingAutoSkyboxReflection);

                // 3. Non-POT and clamped resolutions (30 -> 32, 0 -> 128, 4 -> 16, 4096 -> 2048)
                //    resolve and invalidate cache key when resolution changes.
                var cube32 = ReflectionProbe.defaultTexture;
                Assert.Equal(32, sizes[0]);
                Assert.Same(created[0], cube32);

                ApplySceneLighting(dataA, AmbientMode.Trilight, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, reflectionMode: DefaultReflectionMode.Skybox,
                    reflectionResolution: 0);
                _ = ReflectionProbe.defaultTexture;
                Assert.Equal(128, sizes[1]);

                ApplySceneLighting(dataA, AmbientMode.Trilight, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, reflectionMode: DefaultReflectionMode.Skybox,
                    reflectionResolution: 4);
                _ = ReflectionProbe.defaultTexture;
                Assert.Equal(16, sizes[2]);

                ApplySceneLighting(dataA, AmbientMode.Trilight, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, reflectionMode: DefaultReflectionMode.Skybox,
                    reflectionResolution: 4096);
                var cubeHigh = ReflectionProbe.defaultTexture;
                Assert.Equal(2048, sizes[3]);
                Assert.Same(created[3], cubeHigh);

                // 4. Destroying s_BakedReflection falls back cleanly to ReflectionProbe.Black instead of returning a destroyed object.
                Object.DestroyImmediate(created[3]);
                Assert.Null(RenderSettings.defaultReflection);
                Assert.Same(ReflectionProbe.Black, ReflectionProbe.defaultTexture);

                // 5. Shared cached cubemap across Scene A and additive Scene B survives Scene A unload + ClearDomainState,
                //    and distinct owned cubemap from an unloaded scene is pruned without leaking.
                ApplySceneLighting(dataA, AmbientMode.Trilight, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, reflectionMode: DefaultReflectionMode.Skybox,
                    reflectionResolution: 64);
                var sharedCube = (Cubemap)ReflectionProbe.defaultTexture;
                Assert.False(sharedCube.m_Destroyed);

                SceneManager.SetActiveScene(sceneB);
                ApplySceneLighting(dataB, AmbientMode.Trilight, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, reflectionMode: DefaultReflectionMode.Skybox,
                    reflectionResolution: 64);
                Assert.Same(sharedCube, ReflectionProbe.defaultTexture);

                // Make Scene A active again with a distinct resolution (32) so Scene B holds sharedCube while Scene A holds distinctCube.
                SceneManager.SetActiveScene(sceneA);
                ApplySceneLighting(dataA, AmbientMode.Trilight, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, reflectionMode: DefaultReflectionMode.Skybox,
                    reflectionResolution: 32);
                var distinctCube = (Cubemap)ReflectionProbe.defaultTexture;
                Assert.NotSame(sharedCube, distinctCube);
                Assert.False(sharedCube.m_Destroyed);

                // Unload Scene A (active) and run ClearDomainState: distinctCube is destroyed, sharedCube survives for Scene B!
                RealtimeGI.SceneUnloaded(dataA.Handle.Value);
                SceneManagerInternal.Close(dataA, remove: true);
                RenderSettings.ClearDomainState();
                Assert.True(distinctCube.m_Destroyed);
                Assert.False(sharedCube.m_Destroyed);

                // Switch active to Scene B -> still reflects live sharedCube; unloading Scene B + ClearDomainState destroys sharedCube.
                SceneManager.SetActiveScene(sceneB);
                Assert.Same(sharedCube, ReflectionProbe.defaultTexture);
                RealtimeGI.SceneUnloaded(dataB.Handle.Value);
                SceneManagerInternal.Close(dataB, remove: true);
                RenderSettings.ClearDomainState();
                Assert.True(sharedCube.m_Destroyed);
            }
            finally
            {
                FrameBuilder.InDrawingFrame = prevDrawing;
                DynamicGI.InSkyRender = prevSkyRender;
                RenderSettings.s_BakeAutoSkyboxReflectionForTests = null;
                if (dataA.IsLoaded)
                {
                    RealtimeGI.SceneUnloaded(dataA.Handle.Value);
                    SceneManagerInternal.Close(dataA, remove: true);
                }
                if (dataB.IsLoaded)
                {
                    RealtimeGI.SceneUnloaded(dataB.Handle.Value);
                    SceneManagerInternal.Close(dataB, remove: true);
                }
                RenderSettings.ClearDomainState();
                foreach (var c in created)
                    if (c != null && !c.m_Destroyed) Object.DestroyImmediate(c);
            }
        }

        [Fact]
        public void AutoEnvironmentMigrationMatchesUnity6000VersionAndDanglingLightingDataRules()
        {
            QualitySettings.s_ColorSpace = ColorSpace.Gamma;
            SupportedRenderingFeatures.active.ambientProbeBaking = true;
            SupportedRenderingFeatures.active.defaultReflectionProbeBaking = true;
            ProjectInfo.IsAndroidPlayer = true;

            const string danglingGuid = "deadbeefdeadbeefdeadbeefdeadbeef";
            const string validGuid = "1234567890abcdef1234567890abcdef";
            string danglingRef = $"{{fileID: 11200000, guid: {danglingGuid}, type: 2}}";
            string validRef = $"{{fileID: 11200000, guid: {validGuid}, type: 2}}";
            string validJson = "{\"ambientProbe\":[0.2,0,0,0,0,0,0,0,0,0.3,0,0,0,0,0,0,0,0,0.4,0,0,0,0,0,0,0,0],\"lightmaps\":[],\"lightmapsMode\":0,\"renderers\":[],\"lights\":[],\"reflectionProbes\":[]}";

            var prevReader = RenderSettings.s_ReadLightingDataForTests;
            RenderSettings.s_ReadLightingDataForTests = r =>
                string.Equals(r.Guid, validGuid, StringComparison.OrdinalIgnoreCase) ? validJson : "null";

            var scene = SceneManager.CreateScene("AutoEnvVersionMatrix");
            var data = scene.Data;
            data.Path = "Assets/AutoEnvVersionMatrix.unity";
            SceneManager.SetActiveScene(scene);
            try
            {
                // 1. LightingSettings serializedVersion >= 9 (Unity 6) ignores m_GIWorkflowMode: 0,
                //    while serializedVersion == 8 still migrates it (boundary control).
                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, lightingSettingsVersion: 9);
                Assert.False(RenderSettings.HasPendingAutoSkyboxProbe);
                Assert.False(RenderSettings.HasPendingAutoSkyboxReflection);

                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, lightingSettingsVersion: 8);
                Assert.True(RenderSettings.HasPendingAutoSkyboxProbe);
                Assert.True(RenderSettings.HasPendingAutoSkyboxReflection);

                // 2. LightmapSettings serializedVersion <= 11 ignores m_BakeOnSceneLoad: 1 when
                //    m_GIWorkflowMode == 1 (manual).
                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 11, lightmapGiWorkflowMode: 1, bakeOnSceneLoad: 1,
                    lightingSettingsGiWorkflowMode: null);
                Assert.False(RenderSettings.HasPendingAutoSkyboxProbe);
                Assert.False(RenderSettings.HasPendingAutoSkyboxReflection);

                // 3. LightmapSettings serializedVersion == 12 lets LightingSettings override
                //    m_BakeOnSceneLoad: 1 (both v6 manual and v9 with stale m_GIWorkflowMode: 0),
                //    while null LightingSettings falls back to m_BakeOnSceneLoad: 1.
                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 1, bakeOnSceneLoad: 1,
                    lightingSettingsGiWorkflowMode: 1, lightingSettingsVersion: 6);
                Assert.False(RenderSettings.HasPendingAutoSkyboxProbe);
                Assert.False(RenderSettings.HasPendingAutoSkyboxReflection);

                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 1,
                    lightingSettingsGiWorkflowMode: 0, lightingSettingsVersion: 9);
                Assert.False(RenderSettings.HasPendingAutoSkyboxProbe);
                Assert.False(RenderSettings.HasPendingAutoSkyboxReflection);

                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 1, bakeOnSceneLoad: 1,
                    lightingSettingsGiWorkflowMode: null);
                Assert.True(RenderSettings.HasPendingAutoSkyboxProbe);
                Assert.True(RenderSettings.HasPendingAutoSkyboxReflection);

                // 4. Dangling (missing) m_LightingDataAsset behaves identically to null across
                //    v11/v12/v13, while a valid LightingDataAsset suppresses auto-bake and supplies
                //    its stored ambientProbe.
                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, lightingSettingsVersion: 9,
                    lightingDataAssetRef: danglingRef);
                Assert.False(RenderSettings.HasPendingAutoSkyboxProbe);
                Assert.False(RenderSettings.HasPendingAutoSkyboxReflection);

                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 11, lightmapGiWorkflowMode: 1, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: null, lightingDataAssetRef: danglingRef);
                Assert.False(RenderSettings.HasPendingAutoSkyboxProbe);
                Assert.False(RenderSettings.HasPendingAutoSkyboxReflection);

                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 13, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, lightingSettingsVersion: 6,
                    lightingDataAssetRef: danglingRef);
                Assert.False(RenderSettings.HasPendingAutoSkyboxProbe);
                Assert.False(RenderSettings.HasPendingAutoSkyboxReflection);

                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 11, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: null, lightingDataAssetRef: danglingRef);
                Assert.True(RenderSettings.HasPendingAutoSkyboxProbe);
                Assert.True(RenderSettings.HasPendingAutoSkyboxReflection);

                // Measured on Unity 6000.0.71f1 standalone BuildPlayer: a non-null dangling
                // m_LightingDataAsset GUID behaves identically to {fileID: 0} for v12 legacy
                // AutoGenerate (LightingSettings serializedVersion 4, m_GIWorkflowMode 0) and
                // v13 m_BakeOnSceneLoad: 1, while v12 manual LightingSettings does not auto-bake.
                string dangling112Ref = $"{{fileID: 112000000, guid: {danglingGuid}, type: 2}}";
                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, lightingSettingsVersion: 4,
                    lightingDataAssetRef: dangling112Ref);
                Assert.True(RenderSettings.HasPendingAutoSkyboxProbe);
                Assert.True(RenderSettings.HasPendingAutoSkyboxReflection);

                // Positive control: {fileID: 0} with identical v12 AutoLegacy settings also schedules.
                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, lightingSettingsVersion: 4,
                    lightingDataAssetRef: "{fileID: 0}");
                Assert.True(RenderSettings.HasPendingAutoSkyboxProbe);
                Assert.True(RenderSettings.HasPendingAutoSkyboxReflection);

                // Negative control: v12 manual LightingSettings (m_GIWorkflowMode: 1) with dangling
                // m_LightingDataAsset leaves ambientProbe zero and defaultReflection black.
                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 1, lightingSettingsVersion: 4,
                    lightingDataAssetRef: dangling112Ref);
                Assert.False(RenderSettings.HasPendingAutoSkyboxProbe);
                Assert.False(RenderSettings.HasPendingAutoSkyboxReflection);
                Assert.Equal(0f, RenderSettings.ambientProbe[0, 0], 5);
                Assert.Same(ReflectionProbe.Black, ReflectionProbe.defaultTexture);

                // Positive control: v13 m_BakeOnSceneLoad: 1 with dangling m_LightingDataAsset schedules.
                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 13, lightmapGiWorkflowMode: 1, bakeOnSceneLoad: 1,
                    lightingSettingsGiWorkflowMode: null, lightingDataAssetRef: dangling112Ref);
                Assert.True(RenderSettings.HasPendingAutoSkyboxProbe);
                Assert.True(RenderSettings.HasPendingAutoSkyboxReflection);

                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 13, lightmapGiWorkflowMode: 1, bakeOnSceneLoad: 1,
                    lightingSettingsGiWorkflowMode: null, lightingDataAssetRef: validRef);
                Assert.False(RenderSettings.HasPendingAutoSkyboxProbe);
                Assert.False(RenderSettings.HasPendingAutoSkyboxReflection);
                Assert.Equal(0.2f, RenderSettings.ambientProbe[0, 0], 4);
                Assert.Equal(0.3f, RenderSettings.ambientProbe[1, 0], 4);
                Assert.Equal(0.4f, RenderSettings.ambientProbe[2, 0], 4);

                // 5. Built scene with inline m_AmbientProbe (even all zeros) and null
                //    m_GeneratedSkyboxReflection must not trigger auto-bake for either probe or
                //    default reflection even if m_BakeOnSceneLoad: 1 is serialized.
                ApplySceneLighting(data, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 13, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 1,
                    lightingSettingsGiWorkflowMode: null, includeSerializedZeroAmbientProbe: true);
                Assert.False(RenderSettings.HasPendingAutoSkyboxProbe);
                Assert.False(RenderSettings.HasPendingAutoSkyboxReflection);

                // 6. AsksForBake shares the exact same version & LightingSettings migration rules.
                static LightingSettings ReadLs(int version, int giMode)
                {
                    var ls = new LightingSettings();
                    var doc = UnityYaml.Parse($"%YAML 1.1\n--- !u!850595691 &1\nLightingSettings:\n  serializedVersion: {version}\n  m_GIWorkflowMode: {giMode}\n")[0];
                    ls.ReadSerialized(doc.Body, null);
                    return ls;
                }
                static YNode ReadLm(int version, int giMode, int bakeOnLoad) =>
                    UnityYaml.Parse($"%YAML 1.1\n--- !u!157 &157\nLightmapSettings:\n  serializedVersion: {version}\n  m_GIWorkflowMode: {giMode}\n  m_BakeOnSceneLoad: {bakeOnLoad}\n  m_LightingDataAsset: {{fileID: 0}}\n")[0].Body;

                Assert.False(SceneSettings.AsksForBake(ReadLm(11, 1, 1), default));
                Assert.True(SceneSettings.AsksForBake(ReadLm(11, 0, 0), default));
                Assert.False(SceneSettings.AsksForBake(ReadLm(12, 1, 1), default, ReadLs(6, 1)));
                Assert.False(SceneSettings.AsksForBake(ReadLm(12, 0, 1), default, ReadLs(9, 0)));
                Assert.True(SceneSettings.AsksForBake(ReadLm(12, 1, 0), default, ReadLs(6, 0)));
                Assert.True(SceneSettings.AsksForBake(ReadLm(12, 1, 1), default, null));
            }
            finally
            {
                RenderSettings.s_ReadLightingDataForTests = prevReader;
                RealtimeGI.SceneUnloaded(data.Handle.Value);
                SceneManagerInternal.Close(data, remove: true);
                RenderSettings.ClearDomainState();
            }
        }

        [Fact]
        public void DeferredAutoSkyboxBakeUsesSerializedSceneSunNotRuntimeSpawnedDirectionalLights()
        {
            QualitySettings.s_ColorSpace = ColorSpace.Gamma;
            SupportedRenderingFeatures.active.ambientProbeBaking = true;
            SupportedRenderingFeatures.active.defaultReflectionProbeBaking = true;
            ProjectInfo.IsAndroidPlayer = true;

            int lightPosId = Shader.PropertyToID("_WorldSpaceLightPos0");
            int lightColorId = Shader.PropertyToID("_LightColor0");
            var createdObjects = new List<Object>();

            Light MakeDirectionalLight(string name, Vector3 euler, float intensity, GameObject parent = null)
            {
                var go = new GameObject(name);
                createdObjects.Add(go);
                if (parent != null) go.transform.SetParent(parent.transform, false);
                go.transform.eulerAngles = euler;
                var light = go.AddComponent<Light>();
                light.type = LightType.Directional;
                light.color = Color.white;
                light.intensity = intensity;
                return light;
            }

            var envCamGo = new GameObject("EnvCaptureCam");
            createdObjects.Add(envCamGo);
            var envCam = envCamGo.AddComponent<Camera>();
            envCam.m_EnvironmentCapture = true;

            var sceneCamGo = new GameObject("MainCam");
            createdObjects.Add(sceneCamGo);
            var sceneCam = sceneCamGo.AddComponent<Camera>();

            var ambientDirs = new List<Vector4>();
            var reflectionDirs = new List<Vector4>();
            var ambientColors = new List<Vector4>();
            var reflectionColors = new List<Vector4>();

            RenderSettings.s_BakeAutoSkyboxProbeForTests = () =>
            {
                var props = FrameBuilder.SkyboxLightProperties(envCam, m_SkyMaterial);
                ambientDirs.Add((Vector4)props[lightPosId]);
                ambientColors.Add((Vector4)props[lightColorId]);
                var sh = new SphericalHarmonicsL2();
                sh[0, 0] = ambientDirs.Count * 0.1f;
                return sh;
            };
            RenderSettings.s_BakeAutoSkyboxReflectionForTests = (size, _) =>
            {
                var props = FrameBuilder.SkyboxLightProperties(envCam, m_SkyMaterial);
                reflectionDirs.Add((Vector4)props[lightPosId]);
                reflectionColors.Add((Vector4)props[lightColorId]);
                var cube = new Cubemap(size, TextureFormat.RGBAHalf, true) { name = $"AutoRefl-{reflectionDirs.Count}" };
                createdObjects.Add(cube);
                return cube;
            };

            var sceneA = SceneManager.CreateScene("AutoSkySunA");
            var dataA = sceneA.Data;
            dataA.Path = "Assets/AutoSkySunA.unity";
            var sceneB = SceneManager.CreateScene("AutoSkySunB");
            var dataB = sceneB.Data;
            dataB.Path = "Assets/AutoSkySunB.unity";
            SceneManager.SetActiveScene(sceneA);

            static void AssertVec4Close(Vector4 expected, Vector4 actual)
            {
                Assert.Equal(expected.x, actual.x, 4);
                Assert.Equal(expected.y, actual.y, 4);
                Assert.Equal(expected.z, actual.z, 4);
                Assert.Equal(expected.w, actual.w, 4);
            }

            try
            {
                var skyWithoutSun = new Vector4(
                    LightingGlobals.SkyWithoutSun.x,
                    LightingGlobals.SkyWithoutSun.y,
                    LightingGlobals.SkyWithoutSun.z,
                    0f);

                // 1. Scene with m_Sun: {fileID: 0} and NO serialized directional light; a script
                //    spawns a midday directional light before frame 1. Auto-bake must capture
                //    SkyWithoutSun for both ambientProbe and defaultReflection while live
                //    RenderSettings.sun and main-camera skybox still see the runtime-spawned sun.
                ApplySceneLighting(dataA, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, lightingSettingsVersion: 4,
                    serializedSun: null);
                var runtimeSun = MakeDirectionalLight("RuntimeSpawnedSun", new Vector3(50f, -30f, 0f), 1f);
                Assert.Same(runtimeSun, RenderSettings.sun);

                _ = RenderSettings.ambientProbe;
                var sunlessCube = ReflectionProbe.defaultTexture;
                Assert.Single(ambientDirs);
                Assert.Single(reflectionDirs);
                AssertVec4Close(skyWithoutSun, ambientDirs[0]);
                AssertVec4Close(skyWithoutSun, reflectionDirs[0]);
                Assert.Equal(Vector4.zero, ambientColors[0]);
                Assert.Equal(Vector4.zero, reflectionColors[0]);

                // After auto-bake completes, live camera skybox sees the runtime-spawned sun.
                var liveDir = -runtimeSun.transform.forward;
                var liveProps = FrameBuilder.SkyboxLightProperties(sceneCam, m_SkyMaterial);
                AssertVec4Close(new Vector4(liveDir.x, liveDir.y, liveDir.z, 0f), (Vector4)liveProps[lightPosId]);
                Object.DestroyImmediate(runtimeSun.gameObject);

                // 2. Positive control: scene WITH a serialized directional light (m_Sun: {fileID: 0})
                //    captures the serialized sun direction and invalidates the sunless cache entry.
                var serializedSun = MakeDirectionalLight("SerializedSun", new Vector3(50f, -30f, 0f), 1f);
                var serializedDir = -serializedSun.transform.forward;
                ApplySceneLighting(dataA, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, lightingSettingsVersion: 4,
                    serializedSun: serializedSun);

                // Mutate and destroy the serialized sun before deferred resolution: the load-time
                // snapshot still preserves its serialized direction.
                serializedSun.transform.eulerAngles = new Vector3(5f, 0f, 0f);
                Object.DestroyImmediate(serializedSun.gameObject);

                _ = RenderSettings.ambientProbe;
                var sunlitCube = ReflectionProbe.defaultTexture;
                Assert.Equal(2, ambientDirs.Count);
                Assert.Equal(2, reflectionDirs.Count);
                Assert.NotSame(sunlessCube, sunlitCube);
                AssertVec4Close(new Vector4(serializedDir.x, serializedDir.y, serializedDir.z, 0f), ambientDirs[1]);
                AssertVec4Close(new Vector4(serializedDir.x, serializedDir.y, serializedDir.z, 0f), reflectionDirs[1]);

                // 3. Control: dim serialized directional light (m_Sun: {fileID: 0}) + brighter
                //    runtime-spawned directional light before frame 1 must bake with the dim
                //    serialized light, not the brighter runtime light (matches Unity 6000.0.71f1).
                var dimSerializedSun = MakeDirectionalLight("DimSerializedSun", new Vector3(5f, 0f, 0f), 0.1f);
                var dimDir = -dimSerializedSun.transform.forward;
                ApplySceneLighting(dataA, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, lightingSettingsVersion: 4,
                    serializedSun: dimSerializedSun);
                var brighterRuntimeSun = MakeDirectionalLight("BrighterRuntimeSun", new Vector3(50f, -30f, 0f), 2f);
                Assert.Same(brighterRuntimeSun, RenderSettings.sun);

                _ = RenderSettings.ambientProbe;
                _ = ReflectionProbe.defaultTexture;
                Assert.Equal(3, ambientDirs.Count);
                Assert.Equal(3, reflectionDirs.Count);
                AssertVec4Close(new Vector4(dimDir.x, dimDir.y, dimDir.z, 0f), ambientDirs[2]);
                AssertVec4Close(new Vector4(dimDir.x, dimDir.y, dimDir.z, 0f), reflectionDirs[2]);
                Object.DestroyImmediate(dimSerializedSun.gameObject);

                // 4. Control: serialized directional light under an inactive parent GameObject is
                //    excluded from automatic sun selection (matches Unity 6000.0.71f1).
                var inactiveParent = new GameObject("InactiveParent");
                createdObjects.Add(inactiveParent);
                inactiveParent.SetActive(false);
                var inactiveChildSun = MakeDirectionalLight("InactiveChildSun", new Vector3(30f, 15f, 0f), 1.5f, inactiveParent);
                ApplySceneLighting(dataA, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, lightingSettingsVersion: 4,
                    serializedSun: inactiveChildSun);
                _ = RenderSettings.ambientProbe;
                var inactiveCube = ReflectionProbe.defaultTexture;
                Assert.Equal(4, ambientDirs.Count);
                Assert.Equal(4, reflectionDirs.Count);
                AssertVec4Close(skyWithoutSun, ambientDirs[3]);
                AssertVec4Close(skyWithoutSun, reflectionDirs[3]);
                Object.DestroyImmediate(inactiveParent);

                // 5. Multi-scene control: Scene A (active) has a serialized sun, Scene B is loaded
                //    additively with no serialized sun while brighterRuntimeSun is alive in the world.
                //    Switching active scene to B uses B's sunless snapshot (hitting the sunless cache
                //    from step 4); switching back to A restores A's pending serialized sun snapshot.
                var sceneASun = MakeDirectionalLight("SceneASun", new Vector3(25f, 40f, 0f), 1f);
                var sceneADir = -sceneASun.transform.forward;
                ApplySceneLighting(dataA, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, lightingSettingsVersion: 4,
                    serializedSun: sceneASun, firstOverride: true);
                ApplySceneLighting(dataB, AmbientMode.Skybox, hasSkybox: true,
                    lightmapSettingsVersion: 12, lightmapGiWorkflowMode: 0, bakeOnSceneLoad: 0,
                    lightingSettingsGiWorkflowMode: 0, lightingSettingsVersion: 4,
                    serializedSun: null, firstOverride: false);

                SceneManager.SetActiveScene(sceneB);
                var sceneBProbe = RenderSettings.ambientProbe;
                var sceneBCube = ReflectionProbe.defaultTexture;
                Assert.Equal(0.4f, sceneBProbe[0, 0], 4);
                Assert.Same(inactiveCube, sceneBCube);
                Assert.Equal(4, ambientDirs.Count);
                Assert.Equal(4, reflectionDirs.Count);

                SceneManager.SetActiveScene(sceneA);
                _ = RenderSettings.ambientProbe;
                _ = ReflectionProbe.defaultTexture;
                Assert.Equal(5, ambientDirs.Count);
                Assert.Equal(5, reflectionDirs.Count);
                AssertVec4Close(new Vector4(sceneADir.x, sceneADir.y, sceneADir.z, 0f), ambientDirs[4]);
                AssertVec4Close(new Vector4(sceneADir.x, sceneADir.y, sceneADir.z, 0f), reflectionDirs[4]);

                Object.DestroyImmediate(sceneASun.gameObject);
                Object.DestroyImmediate(brighterRuntimeSun.gameObject);
            }
            finally
            {
                RenderSettings.s_BakeAutoSkyboxProbeForTests = null;
                RenderSettings.s_BakeAutoSkyboxReflectionForTests = null;
                LightingGlobals.s_AutoSkyboxSunOverride = null;
                if (dataA.IsLoaded)
                {
                    RealtimeGI.SceneUnloaded(dataA.Handle.Value);
                    SceneManagerInternal.Close(dataA, remove: true);
                }
                if (dataB.IsLoaded)
                {
                    RealtimeGI.SceneUnloaded(dataB.Handle.Value);
                    SceneManagerInternal.Close(dataB, remove: true);
                }
                RenderSettings.ClearDomainState();
                foreach (var obj in createdObjects)
                    if (obj != null && !obj.m_Destroyed) Object.DestroyImmediate(obj);
            }
        }
    }
}

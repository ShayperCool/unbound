using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.Json;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine;
using UnityEngine.Rendering;
using UnityEngine.SceneManagement;
using Xunit;
using Object = UnityEngine.Object;

namespace Unbound.Tests
{
    /// <summary>
    /// LightingSettings, UnityEditor.Lightmapping's scene settings and ShaderVariantCollection as
    /// the Unity 6000.0.71f1 Editor answers them (tests/projects/lightingassets,
    /// Reference/unity-6000.0.71f1/values.jsonl), plus inputs the probe does not hold.
    /// </summary>
    public class LightingAssetsTests : IDisposable
    {
        readonly Dictionary<string, string> m_Declarations = new Dictionary<string, string>();

        public LightingAssetsTests()
        {
            ShaderPassInfo.ResetForTests();
            ShaderWarmup.s_PrepareForTests = (_, _, _) => { };
            ShaderDeclarations.ResetForTests();
            ShaderDeclarations.s_FrameForTests = 1;
            ShaderDeclarations.s_CallForTests = Call;
        }

        public void Dispose()
        {
            ShaderWarmup.s_PrepareForTests = null;
            ShaderWarmup.s_SendForTests = null;
            ShaderWarmup.s_FlushForTests = null;
            ShaderPassInfo.ResetForTests();
            ShaderDeclarations.s_CallForTests = null;
            ShaderDeclarations.s_FrameForTests = null;
            ShaderDeclarations.ResetForTests();
        }

        string Call(string method, string request)
        {
            using var document = JsonDocument.Parse(request);
            return method == "shader-declarations" && m_Declarations.TryGetValue(document.RootElement.GetProperty("name").GetString(), out var s)
                ? s
                : "{\"found\":false,\"subshaders_known\":false,\"keywords_known\":false,\"transient\":false,\"reason\":\"\",\"subshaders\":[],\"keywords\":[]}";
        }

        static int s_Made;

        /// <summary>A shader whose declarations say it has passes with these LightMode tags (null:
        /// untagged) and these keywords; <paramref name="known"/> false: the host knows neither.</summary>
        Shader Declared(string[] lightModes, string[] keywords, bool known = true)
        {
            var shader = ShaderUtil.CreateShaderAsset("Shader \"Tests/Lighting/S" + (++s_Made) + "\" { SubShader { Pass { } } }");
            var passes = string.Join(",", lightModes.Select(m => "{\"name\":\"\",\"tags\":" + (m == null ? "[]" : "[[\"LIGHTMODE\",\"" + m + "\"]]") + "}"));
            var words = string.Join(",", keywords.Select(k => "{\"name\":\"" + k + "\",\"local\":false,\"dynamic\":false}"));
            string flag = known ? "true" : "false";
            m_Declarations[shader.name] = "{\"found\":true,\"builtin\":false,\"subshaders_known\":" + flag + ",\"keywords_known\":" + flag
                + ",\"transient\":false,\"reason\":\"\",\"subshaders\":[{\"tags\":[],\"passes\":[" + passes + "],\"lod\":0,\"runs\":true}],\"keywords\":[" + words + "]}";
            return shader;
        }

        sealed class Resolver : IReferenceResolver
        {
            internal readonly Dictionary<(string, long), Object> Objects = new Dictionary<(string, long), Object>();
            public Object Resolve(ObjectRef reference, Type expected) =>
                Objects.TryGetValue((reference.Guid ?? "", reference.FileId), out var o) ? o : null;
        }

        static T Read<T>(string yaml, IReferenceResolver resolver = null) where T : Object, new()
        {
            var asset = new T();
            Assert.True(AssetAdapters.TryRead(asset, UnityYaml.Parse(yaml)[0].Body, resolver ?? new Resolver()));
            return asset;
        }

        [Fact]
        public void GlobalWarmupRequestsEveryLoadedShaderWithoutChangingCollectionProgress()
        {
            var first = Declared(new string[] { null }, new[] { "A" });
            var second = Declared(new string[] { null }, Array.Empty<string>());
            // A shader the renderer has no source for is skipped (tests/projects/warmupbuiltin); one
            // it knows that draws nothing under the current pipeline or LOD is still prepared.
            var unknown = Declared(new string[] { null }, Array.Empty<string>());
            var hidden = Declared(new string[] { null }, Array.Empty<string>());
            ShaderPassInfo.s_CallForTests = name => "{\"shader\":\"" + name + "\",\"found\":" + (name == unknown.name || name == hidden.name ? "false" : "true")
                + ",\"known\":" + (name == unknown.name ? "false" : "true") + ",\"tags\":{},\"passes\":[]}";
            first.maximumLOD = 1;
            var collection = new ShaderVariantCollection();
            collection.Add(new ShaderVariantCollection.ShaderVariant(first, PassType.Normal, "A"));
            int flushes = 0;
            var rpcCalls = new List<string>();
            var sent = new Dictionary<string, int>();
            ShaderWarmup.s_FlushForTests = () => flushes++;
            ShaderWarmup.s_SendForTests = json =>
            {
                rpcCalls.Add(json);
                using var document = JsonDocument.Parse(json);
                var root = document.RootElement;
                var shaderField = root.GetProperty("shader").GetString();
                Assert.NotNull(shaderField);
                if (shaderField.StartsWith(ShaderWarmup.BatchShaderPrefix, StringComparison.Ordinal))
                {
                    Assert.False(root.GetProperty("all_variants").GetBoolean());
                    using var batch = JsonDocument.Parse(shaderField.Substring(ShaderWarmup.BatchShaderPrefix.Length));
                    Assert.Equal(JsonValueKind.Array, batch.RootElement.ValueKind);
                    foreach (var item in batch.RootElement.EnumerateArray())
                    {
                        Assert.True(item.GetProperty("all_variants").GetBoolean());
                        Assert.Empty(item.GetProperty("passes").EnumerateArray());
                        Assert.Empty(item.GetProperty("keywords").EnumerateArray());
                        var name = item.GetProperty("shader").GetString();
                        sent[name] = sent.TryGetValue(name, out var count) ? count + 1 : 1;
                    }
                }
                else
                {
                    Assert.True(root.GetProperty("all_variants").GetBoolean());
                    Assert.Empty(root.GetProperty("passes").EnumerateArray());
                    Assert.Empty(root.GetProperty("keywords").EnumerateArray());
                    sent[shaderField] = sent.TryGetValue(shaderField, out var count) ? count + 1 : 1;
                }
            };
            Shader.WarmupAllShaders();
            Assert.Equal(1, flushes);
            Assert.Single(rpcCalls);
            Assert.Equal(1, sent[first.name]);
            Assert.Equal(1, sent[second.name]);
            Assert.False(sent.ContainsKey(unknown.name));
            Assert.Equal(1, sent[hidden.name]);
            Assert.False(collection.isWarmedUp);
            Assert.Equal(0, collection.warmedUpVariantCount);
            Object.DestroyImmediate(collection);
            Object.DestroyImmediate(first);
            Object.DestroyImmediate(second);
            Object.DestroyImmediate(unknown);
            Object.DestroyImmediate(hidden);
        }

        [Fact]
        public void GlobalWarmupDeduplicatesDuplicateSourceNamesInSingleBatch()
        {
            var a = Declared(new string[] { null }, Array.Empty<string>());
            var b = Declared(new string[] { null }, Array.Empty<string>());
            // Both shader objects resolve to the same SourceName; PrepareAll must deduplicate them.
            b.name = a.name;
            var other = Declared(new string[] { null }, Array.Empty<string>());
            ShaderPassInfo.s_CallForTests = name =>
                "{\"shader\":\"" + name + "\",\"found\":true,\"known\":true,\"tags\":{},\"passes\":[]}";
            int flushes = 0;
            var rpcCalls = new List<string>();
            ShaderWarmup.s_FlushForTests = () => flushes++;
            ShaderWarmup.s_SendForTests = rpcCalls.Add;

            Shader.WarmupAllShaders();

            Assert.Equal(1, flushes);
            Assert.Single(rpcCalls);
            using var outer = JsonDocument.Parse(rpcCalls[0]);
            var field = outer.RootElement.GetProperty("shader").GetString();
            Assert.NotNull(field);
            Assert.StartsWith(ShaderWarmup.BatchShaderPrefix, field, StringComparison.Ordinal);
            using var items = JsonDocument.Parse(field.Substring(ShaderWarmup.BatchShaderPrefix.Length));
            var counts = new Dictionary<string, int>();
            foreach (var item in items.RootElement.EnumerateArray())
            {
                Assert.True(item.GetProperty("all_variants").GetBoolean());
                var name = item.GetProperty("shader").GetString();
                counts[name] = counts.TryGetValue(name, out var c) ? c + 1 : 1;
            }
            Assert.Equal(1, counts[a.name]);
            Assert.Equal(1, counts[other.name]);
            Object.DestroyImmediate(a);
            Object.DestroyImmediate(b);
            Object.DestroyImmediate(other);
        }

        // ---------------------------------------------------------------- LightingSettings

        /// <summary>What the host Editor bakes a new, Enlighten or ProgressiveCPU LightingSettings
        /// with: ProgressiveGPU on macOS, ProgressiveCPU on Linux (tests/projects/lightingassets
        /// metal/values.jsonl, values.jsonl).</summary>
        static LightingSettings.Lightmapper EditorsLightmapper =>
            OperatingSystem.IsMacOS() && System.Runtime.InteropServices.RuntimeInformation.ProcessArchitecture == System.Runtime.InteropServices.Architecture.Arm64
                ? LightingSettings.Lightmapper.ProgressiveGPU : LightingSettings.Lightmapper.ProgressiveCPU;

        [Fact]
        public void ANewObjectHasTheEditorsDefaults()
        {
            var s = new LightingSettings();
            Assert.True(s.bakedGI);
            Assert.False(s.realtimeGI);
            Assert.False(s.realtimeEnvironmentLighting);
            Assert.Equal(MixedLightingMode.Shadowmask, s.mixedBakeMode);
            Assert.Equal(EditorsLightmapper, s.lightmapper);
            Assert.Equal((1024, 40f, 2), (s.lightmapMaxSize, s.lightmapResolution, s.lightmapPadding));
            Assert.Equal(LightmapCompression.HighQuality, s.lightmapCompression);
            Assert.Equal(LightmapsMode.CombinedDirectional, s.directionalityMode);
            Assert.Equal(LightingSettings.Sampling.Fixed, s.sampling);
            Assert.Equal((32, 512, 256), (s.directSampleCount, s.indirectSampleCount, s.environmentSampleCount));
            Assert.Equal((2, 2), (s.minBounces, s.maxBounces));
            Assert.Equal(LightingSettings.FilterMode.Auto, s.filteringMode);
            Assert.Equal(LightingSettings.DenoiserType.Optix, s.denoiserTypeAO);
            Assert.Equal((0.5f, 2f, 1f), (s.filteringAtrousPositionSigmaDirect, s.filteringAtrousPositionSigmaIndirect, s.filteringAtrousPositionSigmaAO));
            Assert.Equal(4f, s.lightProbeSampleCountMultiplier);
            Assert.True(s.prioritizeView);
            Assert.True(s.environmentImportanceSampling);
            Assert.Equal("", s.name);
        }

        [Theory]
        [InlineData(100, 128)]
        [InlineData(80, 64)]
        [InlineData(96, 128)]
        [InlineData(3000, 2048)]
        [InlineData(8192, 4096)]
        [InlineData(0, 32)]
        [InlineData(-5, 32)]
        public void LightmapSizesAreTheClosestPowerOfTwoWithin32To4096(int set, int read) =>
            Assert.Equal(read, new LightingSettings { lightmapMaxSize = set }.lightmapMaxSize);

        [Theory]
        [InlineData(48, 64)]
        [InlineData(47, 32)]
        [InlineData(300, 256)]
        [InlineData(200, 256)]
        [InlineData(0, 1)]
        [InlineData(-3, 1)]
        [InlineData(100000, 131072)]
        [InlineData(int.MaxValue, 1 << 30)]
        public void SampleCountsAreTheClosestPowerOfTwo(int set, int read)
        {
            var s = new LightingSettings { directSampleCount = set, indirectSampleCount = set, environmentSampleCount = set };
            Assert.Equal((read, read, read), (s.directSampleCount, s.indirectSampleCount, s.environmentSampleCount));
        }

        [Fact]
        public void SettersClampAsTheEditorDoes()
        {
            var s = new LightingSettings();
            s.lightmapPadding = -3; Assert.Equal(2, s.lightmapPadding);
            s.lightmapPadding = 300; Assert.Equal(100, s.lightmapPadding);
            s.lightmapResolution = -1f; Assert.Equal(0.0001f, s.lightmapResolution);
            s.lightmapResolution = 50000f; Assert.Equal(50000f, s.lightmapResolution);
            s.indirectResolution = -1f; Assert.Equal(0.0001f, s.indirectResolution);
            s.indirectScale = -2f; Assert.Equal(0f, s.indirectScale);
            s.indirectScale = 100f; Assert.Equal(5f, s.indirectScale);
            s.albedoBoost = 0.25f; Assert.Equal(1f, s.albedoBoost);
            s.albedoBoost = 50f; Assert.Equal(10f, s.albedoBoost);
            s.albedoBoost = float.NaN; Assert.True(float.IsNaN(s.albedoBoost));
            s.aoMaxDistance = -1f; Assert.Equal(0f, s.aoMaxDistance);
            s.aoExponentDirect = 20f; Assert.Equal(10f, s.aoExponentDirect);
            s.aoExponentIndirect = -1f; Assert.Equal(0f, s.aoExponentIndirect);
            s.lightProbeSampleCountMultiplier = 0f; Assert.Equal(0.015625f, s.lightProbeSampleCountMultiplier);
            s.filteringGaussianRadiusDirect = 9f; Assert.Equal(5f, s.filteringGaussianRadiusDirect);
            s.filteringAtrousPositionSigmaDirect = 9f; Assert.Equal(2f, s.filteringAtrousPositionSigmaDirect);
            s.filteringAtrousPositionSigmaAO = -1f; Assert.Equal(0f, s.filteringAtrousPositionSigmaAO);
            // Enums: an unknown mixed mode is Shadowmask, any directionality but combined is
            // non-directional, the obsolete backend is the Editor's default; the filter kinds keep anything.
            s.mixedBakeMode = MixedLightingMode.Subtractive; Assert.Equal(MixedLightingMode.Subtractive, s.mixedBakeMode);
            s.mixedBakeMode = (MixedLightingMode)7; Assert.Equal(MixedLightingMode.Shadowmask, s.mixedBakeMode);
            s.mixedBakeMode = (MixedLightingMode)(-1); Assert.Equal(MixedLightingMode.Shadowmask, s.mixedBakeMode);
            s.directionalityMode = (LightmapsMode)5; Assert.Equal(LightmapsMode.NonDirectional, s.directionalityMode);
            s.lightmapper = 0; Assert.Equal(EditorsLightmapper, s.lightmapper);
            s.lightmapper = LightingSettings.Lightmapper.ProgressiveCPU; Assert.Equal(EditorsLightmapper, s.lightmapper);
            s.lightmapper = LightingSettings.Lightmapper.ProgressiveGPU; Assert.Equal(LightingSettings.Lightmapper.ProgressiveGPU, s.lightmapper);
            s.lightmapper = (LightingSettings.Lightmapper)5; Assert.Equal(5, (int)s.lightmapper);
            s.lightmapCompression = (LightmapCompression)9; Assert.Equal(LightmapCompression.HighQuality, s.lightmapCompression);
            s.sampling = (LightingSettings.Sampling)4; Assert.Equal(LightingSettings.Sampling.Fixed, s.sampling);
            s.filteringMode = (LightingSettings.FilterMode)7; Assert.Equal(7, (int)s.filteringMode);
        }

#pragma warning disable 618
        [Fact]
        public void BouncesKeepTheMinimumAtMostTheMaximum()
        {
            var s = new LightingSettings { maxBounces = 2, minBounces = 9 };
            Assert.Equal((2, 2), (s.minBounces, s.maxBounces));
            s.maxBounces = 20; s.minBounces = 9;
            Assert.Equal((9, 20), (s.minBounces, s.maxBounces));
            s.maxBounces = 1;
            Assert.Equal((1, 1), (s.minBounces, s.maxBounces));
            s.maxBounces = 1000; s.minBounces = -4;
            Assert.Equal((0, 100), (s.minBounces, s.maxBounces));
            s.bounces = 3; s.russianRouletteStartBounce = 2;
            Assert.Equal((2, 3), (s.minBounces, s.maxBounces));
        }

        [Fact]
        public void ObsoleteMembersMapToTheirReplacements()
        {
            var s = new LightingSettings { compressLightmaps = false };
            Assert.Equal(LightmapCompression.None, s.lightmapCompression);
            s.compressLightmaps = true;
            Assert.Equal(LightmapCompression.HighQuality, s.lightmapCompression);
            s.autoGenerate = true;
            Assert.False(s.autoGenerate);
            s.filteringGaussianRadiusDirect = 2.7f;
            Assert.Equal(2, s.filteringGaussRadiusDirect);
            s.filteringGaussRadiusIndirect = 3;
            Assert.Equal(3f, s.filteringGaussianRadiusIndirect);
            s.trainingDataDestination = null;
            Assert.Equal("TrainingData", s.trainingDataDestination);
        }
#pragma warning restore 618

        [Theory]
        [InlineData(false, false, false, true)]
        [InlineData(false, true, false, true)]
        [InlineData(true, false, true, false)]
        [InlineData(true, true, false, false)]
        [InlineData(true, true, true, true)]
        public void EnvironmentLightingIsRealtimeWithoutBakedGIOrWhenChosenWithRealtimeGI(bool baked, bool realtime, bool set, bool read)
        {
            var s = new LightingSettings { bakedGI = baked, realtimeGI = realtime, realtimeEnvironmentLighting = set };
            Assert.Equal(read, s.realtimeEnvironmentLighting);
        }

        const string k_Custom = @"%YAML 1.1
--- !u!850595691 &4890085278179872738
LightingSettings:
  m_ObjectHideFlags: 0
  m_Name: Custom
  serializedVersion: 9
  m_EnableBakedLightmaps: 0
  m_EnableRealtimeLightmaps: 1
  m_RealtimeEnvironmentLighting: 0
  m_AlbedoBoost: 2.5
  m_IndirectOutputScale: 1.75
  m_BakeBackend: 2
  m_LightmapMaxSize: 256
  m_BakeResolution: 12.5
  m_Padding: 5
  m_LightmapCompression: 1
  m_AO: 1
  m_AOMaxDistance: 2.25
  m_CompAOExponent: 0.75
  m_CompAOExponentDirect: 0.5
  m_ExtractAO: 1
  m_MixedBakeMode: 1
  m_LightmapsBakeMode: 0
  m_RealtimeResolution: 0.5
  m_PVRCulling: 0
  m_PVRSampling: 1
  m_PVRDirectSampleCount: 64
  m_PVRSampleCount: 256
  m_PVREnvironmentSampleCount: 256
  m_LightProbeSampleCountMultiplier: 2
  m_PVRBounces: 4
  m_PVRMinBounces: 1
  m_PVREnvironmentImportanceSampling: 0
  m_PVRFilteringMode: 2
  m_PVRDenoiserTypeDirect: 0
  m_PVRFilterTypeDirect: 1
  m_PVRFilterTypeIndirect: 2
  m_PVRFilteringGaussRadiusDirect: 2.5
  m_PVRFilteringAtrousPositionSigmaIndirect: 1.5
  m_RespectSceneVisibilityWhenBakingGI: 1
";

        [Fact]
        public void AnAssetReadsItsValuesAndCopiesKeepThem()
        {
            var s = Read<LightingSettings>(k_Custom);
            Assert.False(s.bakedGI);
            Assert.True(s.realtimeGI);
            Assert.True(s.realtimeEnvironmentLighting);
            Assert.Equal(MixedLightingMode.Subtractive, s.mixedBakeMode);
            Assert.Equal((2.5f, 1.75f), (s.albedoBoost, s.indirectScale));
            Assert.Equal(LightingSettings.Lightmapper.ProgressiveGPU, s.lightmapper);
            Assert.Equal((256, 12.5f, 5), (s.lightmapMaxSize, s.lightmapResolution, s.lightmapPadding));
            Assert.Equal(LightmapCompression.LowQuality, s.lightmapCompression);
            Assert.True(s.ao && s.extractAO);
            Assert.Equal((2.25f, 0.75f, 0.5f), (s.aoMaxDistance, s.aoExponentIndirect, s.aoExponentDirect));
            Assert.Equal(LightmapsMode.NonDirectional, s.directionalityMode);
            Assert.Equal(0.5f, s.indirectResolution);
            Assert.False(s.prioritizeView);
            Assert.Equal((64, 256, 256), (s.directSampleCount, s.indirectSampleCount, s.environmentSampleCount));
            Assert.Equal((1, 4), (s.minBounces, s.maxBounces));
            Assert.False(s.environmentImportanceSampling);
            Assert.Equal(LightingSettings.FilterMode.Advanced, s.filteringMode);
            Assert.Equal(LightingSettings.DenoiserType.None, s.denoiserTypeDirect);
            Assert.Equal(LightingSettings.DenoiserType.Optix, s.denoiserTypeIndirect);
            Assert.Equal((LightingSettings.FilterType.ATrous, LightingSettings.FilterType.None), (s.filterTypeDirect, s.filterTypeIndirect));
            Assert.Equal(2.5f, s.filteringGaussianRadiusDirect);
            Assert.Equal(1.5f, s.filteringAtrousPositionSigmaIndirect);
            Assert.True(s.respectSceneVisibilityWhenBakingGI);

            s.name = "Custom";
            var copy = (LightingSettings)Object.Instantiate(s);
            Assert.Equal("Custom(Clone)", copy.name);
            Assert.NotEqual(s.GetInstanceID(), copy.GetInstanceID());
            Assert.Equal((256, 4), (copy.lightmapMaxSize, copy.maxBounces));
            copy.maxBounces = 7;
            Assert.Equal(4, s.maxBounces);
        }

        [Fact]
        public void AnOlderAssetKeepsTheDefaultsOfKeysItLacks()
        {
            var s = Read<LightingSettings>("--- !u!850595691 &1\nLightingSettings:\n  m_Name: Old\n  serializedVersion: 2\n  m_EnableRealtimeLightmaps: 1\n  m_PVREnvironmentMIS: 0\n");
            Assert.True(s.bakedGI && s.realtimeGI);
            Assert.False(s.environmentImportanceSampling);
            Assert.Equal((1024, 512), (s.lightmapMaxSize, s.indirectSampleCount));
            Assert.Equal(LightmapsMode.CombinedDirectional, s.directionalityMode);
        }

        // ---------------------------------------------------------------- Lightmapping

        [Fact]
        public void TheActiveScenesSettingsFollowItsLoadAndAssignments()
        {
            using var scenes = new LightProbesTests.Scenes();
            var plain = scenes.Loaded("Plain");
            var error = Assert.Throws<Exception>(() => Lightmapping.lightingSettings);
            Assert.Equal("Lightmapping.lightingSettings is null. Please assign it to an existing asset or a new instance. ", error.Message);
            Assert.False(Lightmapping.TryGetLightingSettings(out var none));
            Assert.Null(none);
            Assert.Null(Lightmapping.GetLightingSettingsForScene(new Scene(plain.Handle)));
            // Without settings the statics read the defaults, one shared object.
            Assert.Same(Lightmapping.lightingSettingsDefaults, Lightmapping.lightingSettingsDefaults);
            Assert.True(Lightmapping.bakedGI);
            Assert.False(Lightmapping.realtimeGI);

            // A scene's LightmapSettings reference its settings.
            var custom = Read<LightingSettings>(k_Custom);
            var resolver = new Resolver();
            resolver.Objects[("a7b2584dec0792e14bc2d9240f410281", 4890085278179872738)] = custom;
            var lit = scenes.Loaded("Lit");
            SceneSettings.Apply(UnityYaml.Parse("--- !u!157 &3\nLightmapSettings:\n  m_LightingDataAsset: {fileID: 0}\n" +
                "  m_LightingSettings: {fileID: 4890085278179872738, guid: a7b2584dec0792e14bc2d9240f410281, type: 2}\n")[0], resolver, lit);
            Assert.Same(custom, Lightmapping.GetLightingSettingsForScene(new Scene(lit.Handle)));
            Assert.Throws<Exception>(() => Lightmapping.lightingSettings);
            SceneRegistry.Active = lit;
            Assert.Same(custom, Lightmapping.lightingSettings);
            Assert.True(Lightmapping.TryGetLightingSettings(out var found) && found == custom);
            Assert.False(Lightmapping.bakedGI);
            Assert.True(Lightmapping.realtimeGI);

            // Null takes them away without an exception.
            Lightmapping.lightingSettings = null;
            Assert.False(Lightmapping.TryGetLightingSettings(out _));
            Lightmapping.SetLightingSettingsForScenes(new[] { new Scene(plain.Handle), new Scene(lit.Handle) }, custom);
            Assert.Same(custom, Lightmapping.GetLightingSettingsForScene(new Scene(plain.Handle)));
            Lightmapping.SetLightingSettingsForScene(new Scene(lit.Handle), null);
            Assert.Null(Lightmapping.GetLightingSettingsForScene(new Scene(lit.Handle)));

            // Setting a static on a scene without settings gives it new ones.
            Lightmapping.bakedGI = false;
            Assert.True(Lightmapping.TryGetLightingSettings(out var made));
            Assert.NotSame(custom, made);
            Assert.Equal("", made.name);
            Assert.False(made.bakedGI);
            Assert.True(Lightmapping.lightingSettingsDefaults.bakedGI);

            // Destroyed settings are none.
            Object.DestroyImmediate(made);
            Assert.False(Lightmapping.TryGetLightingSettings(out _));
        }

        [Fact]
        public void SettingsEmbeddedInTheSceneFileAreItsSettings()
        {
            using var scenes = new LightProbesTests.Scenes();
            var scene = scenes.Loaded("Embedded");
            var documents = UnityYaml.Parse("--- !u!157 &3\nLightmapSettings:\n  m_LightingDataAsset: {fileID: 0}\n" +
                "  m_LightingSettings: {fileID: 7}\n" + k_Custom.Substring(k_Custom.IndexOf("---", StringComparison.Ordinal)).Replace("&4890085278179872738", "&7"));
            var file = ObjectGraphBuilder.Build(documents, "Assets/Embedded.unity", null, ObjectGraphBuilder.Kind.Scene, scene);
            foreach (var doc in documents) SceneSettings.Apply(doc, file, scene);
            var settings = Lightmapping.lightingSettings;
            Assert.Same(file.Objects[7], settings);
            Assert.Equal("Custom", settings.name);
            Assert.Equal(256, settings.lightmapMaxSize);
        }

        sealed class WarningCapture : ILogHandler, IDisposable
        {
            readonly ILogHandler m_Inner = Debug.unityLogger.logHandler;
            internal readonly List<string> Warnings = new List<string>();

            internal WarningCapture() { Debug.unityLogger.logHandler = this; }

            public void LogFormat(LogType type, Object context, string format, params object[] args)
            {
                if (type == LogType.Warning) Warnings.Add(args == null || args.Length == 0 ? format : string.Format(format, args));
                m_Inner.LogFormat(type, context, format, args);
            }

            public void LogException(Exception exception, Object context) => m_Inner.LogException(exception, context);
            public void Dispose() => Debug.unityLogger.logHandler = m_Inner;
        }

        static JsonElement LightingData(string renderers)
        {
            using var document = JsonDocument.Parse("{\"lightmapsMode\":1,\"lightmaps\":[],\"renderers\":[" + renderers + "]}");
            return document.RootElement.Clone();
        }

        static string Renderer(long id, int indexDynamic) =>
            "{\"object\":" + id + ",\"prefab\":0,\"index\":65535,\"st\":[1,1,0,0],\"indexDynamic\":" + indexDynamic + ",\"stDynamic\":[1,1,0,0]}";

        /// <summary>A renderer with a realtime lightmap (precomputed realtime GI) draws with it:
        /// unity_DynamicLightmap and its realtime scale and offset, DYNAMICLIGHTMAP_ON, and no
        /// light probes; with a baked lightmap too it draws with both. Without a realtime
        /// lightmap index nothing is bound.</summary>
        [Fact]
        public void RealtimeLightmappedRenderersDrawWithTheirRealtimeLightmap()
        {
            var previous = LightmapSettings.lightmaps;
            var go = new GameObject("Realtime");
            var atlas = new Texture2D(8, 8, TextureFormat.RGBAHalf, false, true);
            try
            {
                var renderer = go.AddComponent<MeshRenderer>();
                renderer.m_RealtimeLightmap = atlas;
                renderer.m_RealtimeLightmapMadeFor = 0;
                renderer.realtimeLightmapIndex = 0;
                renderer.realtimeLightmapScaleOffset = new Vector4(0.25f, 0.5f, 0.125f, 0f);
                var keywords = new List<string>();
                var properties = BakedLighting.Apply(renderer, null, keywords);
                Assert.Equal(new[] { "DYNAMICLIGHTMAP_ON" }, keywords);
                Assert.Same(atlas, properties[Shader.PropertyToID("unity_DynamicLightmap")]);
                Assert.Equal(new Vector4(0.25f, 0.5f, 0.125f, 0f), (Vector4)properties[Shader.PropertyToID("unity_DynamicLightmapST")]);
                Assert.False(properties.ContainsKey(Shader.PropertyToID("unity_SHAr")));
                // Decoded as it is in a linear project, raised to 1/2.2 in a gamma-space one
                // (tests/projects/realtimegi --color-space gamma).
                var decode = Shader.PropertyToID("unity_DynamicLightmap_HDR");
                var space = QualitySettings.s_ColorSpace;
                try
                {
                    QualitySettings.s_ColorSpace = ColorSpace.Linear;
                    Assert.Equal(new Vector4(1f, 1f, 0f, 0f), (Vector4)BakedLighting.Apply(renderer, null, new List<string>())[decode]);
                    QualitySettings.s_ColorSpace = ColorSpace.Gamma;
                    Assert.Equal(new Vector4(1f, 1f / 2.2f, 0f, 0f), (Vector4)BakedLighting.Apply(renderer, null, new List<string>())[decode]);
                }
                finally
                {
                    QualitySettings.s_ColorSpace = space;
                }

                LightmapSettings.lightmaps = new[] { new LightmapData { lightmapColor = new Texture2D(4, 4, TextureFormat.RGBAHalf, false) } };
                renderer.lightmapIndex = 0;
                keywords.Clear();
                properties = BakedLighting.Apply(renderer, null, keywords);
                Assert.Equal(new[] { "DYNAMICLIGHTMAP_ON", "LIGHTMAP_ON" }, keywords);
                Assert.Same(atlas, properties[Shader.PropertyToID("unity_DynamicLightmap")]);

                renderer.lightmapIndex = -1;
                renderer.realtimeLightmapIndex = -1;
                keywords.Clear();
                BakedLighting.Apply(renderer, null, keywords, probes: false);
                Assert.Empty(keywords);
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(go);
                UnityEngine.Object.DestroyImmediate(atlas);
                LightmapSettings.lightmaps = previous;
            }
        }

        /// <summary>With directional lightmaps a renderer whose realtime lightmap has a
        /// directionality draws with it too: unity_DynamicDirectionality and
        /// DIRLIGHTMAP_COMBINED, once whichever lightmaps it has. In the non-directional mode,
        /// or before the directionality exists, it draws as without one.</summary>
        [Fact]
        public void DirectionalRealtimeLightmapsBindTheirDirectionality()
        {
            var previous = LightmapSettings.lightmaps;
            var mode = LightmapSettings.lightmapsMode;
            var go = new GameObject("Directional");
            var atlas = new Texture2D(8, 8, TextureFormat.RGBAHalf, false, true);
            var directionality = new Texture2D(8, 8, TextureFormat.RGBA32, false, true);
            var bakedDirection = new Texture2D(4, 4, TextureFormat.RGBA32, false, true);
            int id = Shader.PropertyToID("unity_DynamicDirectionality");
            try
            {
                var renderer = go.AddComponent<MeshRenderer>();
                renderer.m_RealtimeLightmap = atlas;
                renderer.m_RealtimeLightmapMadeFor = 0;
                renderer.realtimeLightmapIndex = 0;
                var keywords = new List<string>();

                LightmapSettings.lightmapsMode = LightmapsMode.CombinedDirectional;
                var properties = BakedLighting.Apply(renderer, null, keywords);
                Assert.Equal(new[] { "DYNAMICLIGHTMAP_ON" }, keywords);
                // Without a directionality of its own the renderer draws undirected; under a
                // baked lightmap's keyword it would read a direction that changes nothing.
                var flat = Assert.IsType<Texture2D>(properties[id]);
                Assert.Equal(new Color(0.5f, 0.5f, 0.5f, 0.5f), flat.GetPixel(0, 0));

                renderer.m_RealtimeDirectionality = directionality;
                keywords.Clear();
                properties = BakedLighting.Apply(renderer, null, keywords);
                Assert.Equal(new[] { "DYNAMICLIGHTMAP_ON", "DIRLIGHTMAP_COMBINED" }, keywords);
                Assert.Same(directionality, properties[id]);

                LightmapSettings.lightmaps = new[] { new LightmapData
                {
                    lightmapColor = new Texture2D(4, 4, TextureFormat.RGBAHalf, false),
                    lightmapDir = bakedDirection,
                } };
                renderer.lightmapIndex = 0;
                keywords.Clear();
                properties = BakedLighting.Apply(renderer, null, keywords);
                Assert.Equal(new[] { "DYNAMICLIGHTMAP_ON", "DIRLIGHTMAP_COMBINED", "LIGHTMAP_ON" }, keywords);
                Assert.Same(directionality, properties[id]);
                Assert.Same(bakedDirection, properties[Shader.PropertyToID("unity_LightmapInd")]);

                // A baked lightmap without a direction of its own, under the realtime one's
                // keyword: the flat direction.
                LightmapSettings.lightmaps = new[] { new LightmapData { lightmapColor = new Texture2D(4, 4, TextureFormat.RGBAHalf, false) } };
                keywords.Clear();
                properties = BakedLighting.Apply(renderer, null, keywords);
                Assert.Equal(new[] { "DYNAMICLIGHTMAP_ON", "DIRLIGHTMAP_COMBINED", "LIGHTMAP_ON" }, keywords);
                Assert.Same(flat, properties[Shader.PropertyToID("unity_LightmapInd")]);
                // And the other way round: the baked direction's keyword with a realtime
                // lightmap that has no directionality yet.
                LightmapSettings.lightmaps = new[] { new LightmapData
                {
                    lightmapColor = new Texture2D(4, 4, TextureFormat.RGBAHalf, false),
                    lightmapDir = bakedDirection,
                } };
                renderer.m_RealtimeDirectionality = null;
                keywords.Clear();
                properties = BakedLighting.Apply(renderer, null, keywords);
                Assert.Equal(new[] { "DYNAMICLIGHTMAP_ON", "LIGHTMAP_ON", "DIRLIGHTMAP_COMBINED" }, keywords);
                Assert.Same(flat, properties[id]);
                Assert.Same(bakedDirection, properties[Shader.PropertyToID("unity_LightmapInd")]);

                LightmapSettings.lightmapsMode = LightmapsMode.NonDirectional;
                keywords.Clear();
                properties = BakedLighting.Apply(renderer, null, keywords);
                Assert.Equal(new[] { "DYNAMICLIGHTMAP_ON", "LIGHTMAP_ON" }, keywords);
                Assert.False(properties.ContainsKey(id));
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(go);
                UnityEngine.Object.DestroyImmediate(atlas);
                UnityEngine.Object.DestroyImmediate(directionality);
                UnityEngine.Object.DestroyImmediate(bakedDirection);
                LightmapSettings.lightmaps = previous;
                LightmapSettings.lightmapsMode = mode;
            }
        }

        /// <summary>A realtime lightmap index with no realtime lightmap behind it (a script's)
        /// draws with DYNAMICLIGHTMAP_ON and a grey texture of half alpha for the lightmap and,
        /// with directional lightmaps, for its directionality under DIRLIGHTMAP_COMBINED, with or
        /// without a baked lightmap (tests/projects/terrainlightmaps cases 29-35). An index the
        /// scene's lighting data gave, whose realtime GI Unbound has not produced (and a clone of
        /// its renderer), and the no-lightmap indices draw without it.</summary>
        [Fact]
        public void RealtimeIndicesWithoutRealtimeLightmapsDrawGrey()
        {
            var previous = LightmapSettings.lightmaps;
            var mode = LightmapSettings.lightmapsMode;
            var space = QualitySettings.s_ColorSpace;
            var go = new GameObject("Absent");
            GameObject clone = null;
            var bakedDirection = new Texture2D(4, 4, TextureFormat.RGBA32, false, true);
            int map = Shader.PropertyToID("unity_DynamicLightmap"), direction = Shader.PropertyToID("unity_DynamicDirectionality");
            try
            {
                QualitySettings.s_ColorSpace = ColorSpace.Gamma;
                LightmapSettings.lightmaps = Array.Empty<LightmapData>();
                LightmapSettings.lightmapsMode = LightmapsMode.NonDirectional;
                var renderer = go.AddComponent<MeshRenderer>();
                renderer.realtimeLightmapIndex = 5;
                renderer.realtimeLightmapScaleOffset = new Vector4(0.5f, 0.25f, 0f, 0.5f);
                var keywords = new List<string>();
                var properties = BakedLighting.Apply(renderer, null, keywords);
                Assert.Equal(new[] { "DYNAMICLIGHTMAP_ON" }, keywords);
                var grey = Assert.IsType<Texture2D>(properties[map]);
                Assert.Same(DefaultTextures.HalfGray, grey);
                Assert.Equal(new Color32(128, 128, 128, 128), grey.GetPixels32()[0]);
                Assert.False(grey.m_Linear);
                Assert.Equal(new Vector4(0.5f, 0.25f, 0f, 0.5f), (Vector4)properties[Shader.PropertyToID("unity_DynamicLightmapST")]);
                Assert.Equal(new Vector4(1f, 1f / 2.2f, 0f, 0f), (Vector4)properties[Shader.PropertyToID("unity_DynamicLightmap_HDR")]);
                Assert.False(properties.ContainsKey(direction));

                LightmapSettings.lightmapsMode = LightmapsMode.CombinedDirectional;
                keywords.Clear();
                properties = BakedLighting.Apply(renderer, null, keywords);
                Assert.Equal(new[] { "DYNAMICLIGHTMAP_ON", "DIRLIGHTMAP_COMBINED" }, keywords);
                Assert.Same(DefaultTextures.HalfGray, properties[direction]);

                // Index 0 beside a directional baked lightmap: both, the keyword once.
                LightmapSettings.lightmaps = new[] { new LightmapData
                {
                    lightmapColor = new Texture2D(4, 4, TextureFormat.RGBAHalf, false),
                    lightmapDir = bakedDirection,
                } };
                renderer.lightmapIndex = 0;
                renderer.realtimeLightmapIndex = 0;
                keywords.Clear();
                properties = BakedLighting.Apply(renderer, null, keywords);
                Assert.Equal(new[] { "DYNAMICLIGHTMAP_ON", "DIRLIGHTMAP_COMBINED", "LIGHTMAP_ON" }, keywords);
                Assert.Same(DefaultTextures.HalfGray, properties[map]);
                Assert.Same(bakedDirection, properties[Shader.PropertyToID("unity_LightmapInd")]);

                // The lighting data's index whose realtime lightmap Unbound has not produced,
                // and a clone of its renderer.
                renderer.m_RealtimeLightmapFromData = true;
                keywords.Clear();
                properties = BakedLighting.Apply(renderer, null, keywords);
                Assert.Equal(new[] { "LIGHTMAP_ON", "DIRLIGHTMAP_COMBINED" }, keywords);
                Assert.False(properties.ContainsKey(map));
                clone = Object.Instantiate(go);
                var cloned = clone.GetComponent<MeshRenderer>();
                Assert.Equal(0, cloned.realtimeLightmapIndex);
                keywords.Clear();
                properties = BakedLighting.Apply(cloned, null, keywords);
                Assert.Equal(new[] { "LIGHTMAP_ON", "DIRLIGHTMAP_COMBINED" }, keywords);
                Assert.False(properties.ContainsKey(map));

                renderer.m_RealtimeLightmapFromData = false;
                renderer.lightmapIndex = -1;
                foreach (int none in new[] { -1, 0xFFFE, 0xFFFF })
                {
                    renderer.realtimeLightmapIndex = none;
                    keywords.Clear();
                    BakedLighting.Apply(renderer, null, keywords, probes: false);
                    Assert.Empty(keywords);
                }
                // Lightmaps the pipeline does not ask for: none.
                renderer.realtimeLightmapIndex = 5;
                keywords.Clear();
                BakedLighting.Apply(renderer, null, keywords, lightmaps: false, probes: false);
                Assert.Empty(keywords);
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(go);
                if (clone != null) UnityEngine.Object.DestroyImmediate(clone);
                UnityEngine.Object.DestroyImmediate(bakedDirection);
                LightmapSettings.lightmaps = previous;
                LightmapSettings.lightmapsMode = mode;
                QualitySettings.s_ColorSpace = space;
            }
        }

        /// <summary>Realtime lightmap indices with a realtime lightmap behind them that Unbound
        /// has not made draw without one and say so once: an index the scene's lighting data gives
        /// (until a script changes it), and one at which a loaded scene's realtime GI has an atlas
        /// (Unbound's own bake gives its renderers such indices), or a renderer's made atlas under
        /// a script's other index. Past the loaded atlases a script's index draws grey.</summary>
        [Fact]
        public void RealtimeIndicesOfRealtimeGIDrawWithoutTheGreyLightmap()
        {
            const System.Reflection.BindingFlags Hidden = System.Reflection.BindingFlags.Static | System.Reflection.BindingFlags.Instance | System.Reflection.BindingFlags.NonPublic;
            var previous = LightmapSettings.lightmaps;
            var mode = LightmapSettings.lightmapsMode;
            var scenes = (System.Collections.IList)typeof(RealtimeGI).GetField("s_Scenes", Hidden).GetValue(null);
            var type = typeof(RealtimeGI).GetNestedType("GIScene", Hidden);
            var loaded = Activator.CreateInstance(type, true);
            type.GetField("Atlases", Hidden).SetValue(loaded, new Texture2D[2]);
            var go = new GameObject("Indexed");
            var atlas = new Texture2D(8, 8, TextureFormat.RGBAHalf, false, true);
            int map = Shader.PropertyToID("unity_DynamicLightmap");
            // The warning is logged on its first use in the process: forget earlier ones.
            var hits = (System.Collections.Concurrent.ConcurrentDictionary<string, int>)typeof(Unbound.Runtime.Stubs).GetField("Hits", Hidden).GetValue(null);
            hits.TryRemove("Renderer.realtimeLightmapIndex", out _);
            try
            {
                LightmapSettings.lightmaps = Array.Empty<LightmapData>();
                var renderer = go.AddComponent<MeshRenderer>();
                var file = new LoadedFile();
                file.Objects[1] = renderer;
                BakedLighting.Read(LightingData(Renderer(1, 3)), file);
                LightmapSettings.lightmapsMode = LightmapsMode.NonDirectional;
                Assert.Equal(3, renderer.realtimeLightmapIndex);
                Assert.True(renderer.m_RealtimeLightmapFromData);
                BakedLighting.s_WarnedUnmadeRealtimeLightmap = false;
                var keywords = new List<string>();
                Dictionary<int, object> properties;
                using (var capture = new WarningCapture())
                {
                    properties = BakedLighting.Apply(renderer, null, keywords, probes: false);
                    BakedLighting.Apply(renderer, null, new List<string>(), probes: false);
                    Assert.Single(capture.Warnings, w => w.Contains("Renderer.realtimeLightmapIndex points at a realtime lightmap Unbound has not made"));
                }
                Assert.Empty(keywords);
                Assert.True(properties == null || !properties.ContainsKey(map));

                // A script's other index: none of the lighting data's; past every atlas, grey.
                renderer.realtimeLightmapIndex = 3;
                Assert.True(renderer.m_RealtimeLightmapFromData);
                renderer.realtimeLightmapIndex = 4;
                Assert.False(renderer.m_RealtimeLightmapFromData);
                keywords.Clear();
                properties = BakedLighting.Apply(renderer, null, keywords, probes: false);
                Assert.Equal(new[] { "DYNAMICLIGHTMAP_ON" }, keywords);
                Assert.Same(DefaultTextures.HalfGray, properties[map]);

                // At a loaded scene's atlas (as Unbound's own bake gives them): without it;
                // past them, grey.
                scenes.Add(loaded);
                renderer.realtimeLightmapIndex = 1;
                keywords.Clear();
                properties = BakedLighting.Apply(renderer, null, keywords, probes: false);
                Assert.Empty(keywords);
                renderer.realtimeLightmapIndex = 2;
                keywords.Clear();
                properties = BakedLighting.Apply(renderer, null, keywords, probes: false);
                Assert.Equal(new[] { "DYNAMICLIGHTMAP_ON" }, keywords);
                Assert.Same(DefaultTextures.HalfGray, properties[map]);

                // A renderer whose atlas was made at index 0: drawn with it there only.
                renderer.realtimeLightmapIndex = 0;
                renderer.m_RealtimeLightmap = atlas;
                renderer.m_RealtimeLightmapMadeFor = 0;
                keywords.Clear();
                properties = BakedLighting.Apply(renderer, null, keywords, probes: false);
                Assert.Equal(new[] { "DYNAMICLIGHTMAP_ON" }, keywords);
                Assert.Same(atlas, properties[map]);
                renderer.realtimeLightmapIndex = 1;
                keywords.Clear();
                BakedLighting.Apply(renderer, null, keywords, probes: false);
                Assert.Empty(keywords);
                renderer.realtimeLightmapIndex = 9;
                keywords.Clear();
                properties = BakedLighting.Apply(renderer, null, keywords, probes: false);
                Assert.Same(DefaultTextures.HalfGray, properties[map]);

                // A terrain's index from lighting data, then a script's.
                var terrain = new GameObject("Terrain").AddComponent<Terrain>();
                try
                {
                    file.Objects[2] = terrain;
                    BakedLighting.Read(LightingData(Renderer(2, 3)), file);
                    Assert.True(terrain.m_RealtimeLightmapFromData);
                    terrain.realtimeLightmapIndex = 5;
                    Assert.False(terrain.m_RealtimeLightmapFromData);
                }
                finally
                {
                    UnityEngine.Object.DestroyImmediate(terrain.gameObject);
                }
            }
            finally
            {
                scenes.Remove(loaded);
                UnityEngine.Object.DestroyImmediate(go);
                UnityEngine.Object.DestroyImmediate(atlas);
                LightmapSettings.lightmaps = previous;
                LightmapSettings.lightmapsMode = mode;
            }
        }

        [Fact]
        public void TheDoctorChecksSettingsTogetherWithSceneLightingData()
        {
            var coverage = ClassCoverage.Report("6000.0.71f1", new[] {
                new ClassCoverage.Found { ClassId = 850595691, TypeName = "LightingSettings" },
                new ClassCoverage.Found { ClassId = 200, TypeName = "ShaderVariantCollection" },
            });
            Assert.All(coverage.Classes, entry => Assert.Equal("Read", entry.Reading));
            JsonElement Body(string text)
            {
                using var document = JsonDocument.Parse(text);
                return document.RootElement.Clone();
            }
            var results = FieldCoverage.Report(new List<FieldCoverage.Input> {
                new FieldCoverage.Input { ClassId = 850595691, FileId = 1, Body = Body("{\"m_EnableRealtimeLightmaps\":\"1\"}") },
                new FieldCoverage.Input { ClassId = 850595691, FileId = 2, Body = Body("{}") },
                new FieldCoverage.Input { ClassId = 157, FileId = 3, Body = Body("{\"m_LightingDataAsset\":{\"fileID\":\"42\",\"guid\":\"abc\"},\"m_LightingSettings\":{\"fileID\":\"1\"}}") },
            });
            Assert.All(results, result => Assert.Null(result.Error));
            Assert.True(results[0].Lighting.RealtimeGI);
            Assert.False(results[1].Lighting.RealtimeGI);
            Assert.Contains("m_EnableRealtimeLightmaps", results[0].Consumed);
            Assert.Equal("abc", results[2].Lighting.DataGuid);
            Assert.Equal(42, results[2].Lighting.DataId);
            Assert.Null(results[2].Lighting.SettingsGuid);
            Assert.Equal(1, results[2].Lighting.SettingsId);
            Assert.Equal(2, BakedLighting.RealtimeContributors(LightingData(
                Renderer(1, -1) + "," + Renderer(2, 0) + "," + Renderer(3, 65533) + "," + Renderer(4, 65534) + "," + Renderer(5, 65535))));
        }

        // ---------------------------------------------------------------- ShaderVariantCollection

        static ShaderVariantCollection.ShaderVariant V(Shader shader, PassType pass, params string[] keywords) =>
            new ShaderVariantCollection.ShaderVariant { shader = shader, passType = pass, keywords = keywords };

        static string State(ShaderVariantCollection c) => $"{c.shaderCount} {c.variantCount} {c.warmedUpVariantCount} {c.isWarmedUp}";

        [Fact]
        public void QueriesKeepDeclaredKeywordsOnceInNameOrder()
        {
            var shader = Declared(new[] { null, "FORWARDBASE" }, new[] { "PLAIN_ON", "RED_ON", "DIRECTIONAL", "CASTER_ON" });
            var unlit = Declared(new string[] { null }, new string[0]);
            var c = new ShaderVariantCollection();
            Assert.Equal("0 0 0 False", State(c));
            Assert.True(c.Add(V(shader, PassType.Normal, "PLAIN_ON", "RED_ON")));
            Assert.False(c.Add(V(shader, PassType.Normal, "RED_ON", "PLAIN_ON")));
            Assert.True(c.Add(V(shader, PassType.Normal, "RED_ON", "RED_ON")));
            Assert.True(c.Contains(V(shader, PassType.Normal, "RED_ON")));
            // An undeclared keyword is dropped: the variant without keywords.
            Assert.True(c.Add(V(shader, PassType.Normal, "NOPE")));
            Assert.True(c.Contains(V(shader, PassType.Normal)));
            Assert.True(c.Contains(V(shader, PassType.Normal, (string[])null)));
            Assert.False(c.Add(V(shader, PassType.Normal, "RED_ON PLAIN_ON")));
            // A keyword of another pass of the shader is kept; pass types are not checked.
            Assert.True(c.Add(V(shader, PassType.Normal, "CASTER_ON")));
            Assert.True(c.Add(V(shader, PassType.Deferred)));
            Assert.True(c.Add(V(unlit, PassType.Normal, null)));
            Assert.False(c.Add(V(null, PassType.Normal)));
            Assert.False(c.Add(default));
            Assert.Equal("2 6 0 False", State(c));
            Assert.False(c.Remove(V(shader, PassType.ForwardBase, "DIRECTIONAL")));
            Assert.True(c.Remove(V(shader, PassType.Normal, "RED_ON", "PLAIN_ON")));
            Assert.False(c.Remove(V(null, PassType.Normal)));
            // A shader stays counted without variants, until Clear.
            Assert.True(c.Remove(V(unlit, PassType.Normal)));
            Assert.Equal("2 4 0 False", State(c));
            c.Clear();
            Assert.Equal("0 0 0 False", State(c));
        }

        [Fact]
        public void WithoutDeclarationsQueriesKeepEveryKeywordName()
        {
            var shader = Declared(new string[] { null }, new string[0], known: false);
            var c = new ShaderVariantCollection();
            Assert.True(c.Add(V(shader, PassType.Normal, "B", "A", "", "A")));
            Assert.True(c.Contains(V(shader, PassType.Normal, "A", "B")));
            // Not a keyword name either way.
            Assert.True(c.Contains(V(shader, PassType.Normal, "A", "B", "A B")));
            Assert.False(c.Contains(V(shader, PassType.Normal, "A")));
        }

        [Fact]
        public void PassSourcesBoundCyclesAndPreferAnOwnPass()
        {
            var a = Declared(new[] { "ForwardBase" }, Array.Empty<string>());
            var b = Declared(new[] { "ForwardBase" }, Array.Empty<string>());
            Shader.Register(a); Shader.Register(b);
            string Info(string name, string fallback, string mode) => JsonSerializer.Serialize(new {
                shader = name, found = true, tags = new Dictionary<string, string>(), fallback,
                passes = new[] { new { name = "Test", tags = new Dictionary<string, string> { ["LightMode"] = mode } } }
            });
            ShaderPassInfo.s_CallForTests = name => Info(name, name == a.name ? b.name : a.name, "ForwardBase");
            int visits = 0;
            Assert.Null(ShaderPassInfo.FindPassSource(a, info => { visits++; return info.ShadowCasterPass >= 0; }, out _));
            Assert.InRange(visits, 2, 16);
            ShaderPassInfo.ResetForTests();
            int fallbackQueries = 0;
            ShaderPassInfo.s_CallForTests = name => {
                if (name != a.name) fallbackQueries++;
                return Info(name, b.name, "ShadowCaster");
            };
            Assert.Same(a, ShaderPassInfo.FindPassSource(a, info => info.ShadowCasterPass >= 0, out var selected));
            Assert.Equal(0, selected.ShadowCasterPass);
            Assert.Equal(0, fallbackQueries);
        }

        [Fact]
        public void WarmupPreparesOnlyNewVariantsAndSaturatesWithoutOverflow()
        {
            var shader = Declared(new string[] { null }, new[] { "A", "B", "C" });
            var c = new ShaderVariantCollection();
            Assert.True(c.WarmUpProgressively(1));
            Assert.False(c.isWarmedUp);
            c.WarmUp();
            Assert.True(c.isWarmedUp);
            foreach (var k in new[] { "A", "B", "C" }) c.Add(V(shader, PassType.Normal, k));
            var prepared = new List<string>();
            ShaderWarmup.s_PrepareForTests = (s, p, k) => { Assert.Same(shader, s); Assert.Equal(PassType.Normal, p); prepared.Add(string.Join(" ", k)); };
            Assert.False(c.WarmUpProgressively(1));
            Assert.Single(prepared);
            Assert.True(c.WarmUpProgressively(int.MaxValue));
            Assert.Equal(3, prepared.Count);
            Assert.Equal(3, c.warmedUpVariantCount);
            c.WarmUp();
            Assert.True(c.WarmUpProgressively(int.MaxValue));
            Assert.Equal(3, prepared.Count);
            Assert.True(c.Remove(V(shader, PassType.Normal, "B")));
            c.WarmUp();
            Assert.Equal(5, prepared.Count);
        }

        sealed class LogCapture : ILogHandler
        {
            internal readonly List<(LogType Type, string Text)> Logs = new List<(LogType, string)>();
            public void LogFormat(LogType type, Object context, string format, params object[] args) => Logs.Add((type, string.Format(format, args)));
            public void LogException(Exception exception, Object context) => Logs.Add((LogType.Exception, exception.Message));
        }

        [Fact]
        public void WarmupSkipsAShaderTheRendererCannotCompileAndWarnsOnce()
        {
            // As the Editor warms built-in shaders without published source (tests/projects/warmupbuiltin).
            var shader = Declared(new string[] { null }, Array.Empty<string>());
            ShaderWarmup.s_PrepareForTests = null;
            var hidden = Declared(new string[] { null }, Array.Empty<string>());
            ShaderPassInfo.s_CallForTests = name => "{\"shader\":\"" + name + "\",\"found\":false,\"known\":" + (name == hidden.name ? "true" : "false") + ",\"tags\":{},\"passes\":[]}";
            var sent = new List<string>();
            ShaderWarmup.s_SendForTests = sent.Add;
            var first = new ShaderVariantCollection();
            first.Add(V(shader, PassType.Normal));
            var second = new ShaderVariantCollection();
            second.Add(V(shader, PassType.Normal));
            var logger = Debug.unityLogger;
            var previousHandler = logger.logHandler;
            bool previousEnabled = logger.logEnabled;
            var previousFilter = logger.filterLogType;
            var capture = new LogCapture();
            try
            {
                logger.logHandler = capture;
                logger.logEnabled = true;
                logger.filterLogType = LogType.Log;
                Assert.False(first.WarmUpProgressively(0));
                first.WarmUp();
                Assert.True(second.WarmUpProgressively(1));
                var third = new ShaderVariantCollection();
                third.Add(V(hidden, PassType.Normal));
                third.WarmUp();
                Assert.True(third.isWarmedUp);
            }
            finally
            {
                logger.logHandler = previousHandler;
                logger.logEnabled = previousEnabled;
                logger.filterLogType = previousFilter;
            }
            Assert.True(first.isWarmedUp);
            Assert.Equal(1, first.warmedUpVariantCount);
            Assert.True(second.isWarmedUp);
            Assert.Empty(sent);
            Assert.Single(capture.Logs, l => l.Type == LogType.Warning && l.Text.Contains(shader.name, StringComparison.Ordinal)
                && l.Text.Contains("has no source", StringComparison.Ordinal));
            Assert.Single(capture.Logs, l => l.Type == LogType.Warning && l.Text.Contains(hidden.name, StringComparison.Ordinal)
                && l.Text.Contains("draws no SubShader", StringComparison.Ordinal));
        }

        [Fact]
        public void FailedPreparationDoesNotClaimACompletedVariant()
        {
            var shader = Declared(new string[] { null }, new[] { "A" });
            var c = new ShaderVariantCollection();
            c.Add(V(shader, PassType.Normal, "A"));
            ShaderWarmup.s_PrepareForTests = (_, _, _) => throw new NotSupportedException("unsupported test program");
            Assert.Throws<NotSupportedException>(() => c.WarmUp());
            Assert.Equal(0, c.warmedUpVariantCount);
            Assert.False(c.isWarmedUp);
            ShaderWarmup.s_PrepareForTests = (_, _, _) => { };
            c.WarmUp();
            Assert.True(c.isWarmedUp);
        }

        [Fact]
        public void WarmUpBatchesMultipleVariantsIntoSingleFlushAndSingleNativeCall()
        {
            var s1 = Declared(new string[] { null }, new[] { "A", "B" });
            var s2 = Declared(new string[] { null }, new[] { "C" });
            ShaderWarmup.s_PrepareForTests = null;
            ShaderPassInfo.s_CallForTests = name =>
                "{\"shader\":\"" + name + "\",\"found\":true,\"known\":true,\"tags\":{},\"passes\":[{\"name\":\"\",\"tags\":{}}]}";
            int flushes = 0;
            var sent = new List<string>();
            ShaderWarmup.s_FlushForTests = () => flushes++;
            ShaderWarmup.s_SendForTests = sent.Add;

            var c = new ShaderVariantCollection();
            c.Add(V(s1, PassType.Normal));
            c.Add(V(s1, PassType.Normal, "A"));
            c.Add(V(s1, PassType.Normal, "B"));
            c.Add(V(s2, PassType.Normal, "C"));

            c.WarmUp();

            Assert.True(c.isWarmedUp);
            Assert.Equal(4, c.warmedUpVariantCount);
            Assert.Equal(1, flushes);
            Assert.Single(sent);

            using var outer = JsonDocument.Parse(sent[0]);
            var shaderField = outer.RootElement.GetProperty("shader").GetString();
            Assert.NotNull(shaderField);
            Assert.StartsWith(ShaderWarmup.BatchShaderPrefix, shaderField, StringComparison.Ordinal);
            var payload = shaderField.Substring(ShaderWarmup.BatchShaderPrefix.Length);
            using var items = JsonDocument.Parse(payload);
            Assert.Equal(JsonValueKind.Array, items.RootElement.ValueKind);
            Assert.Equal(4, items.RootElement.GetArrayLength());
            foreach (var item in items.RootElement.EnumerateArray())
            {
                Assert.False(item.GetProperty("all_variants").GetBoolean());
                Assert.Equal(1, item.GetProperty("passes").GetArrayLength());
                Assert.Equal(0, item.GetProperty("passes")[0].GetInt32());
            }

            // Re-warming an already-warm collection must not flush or send again.
            c.WarmUp();
            Assert.Equal(1, flushes);
            Assert.Single(sent);
        }

        [Fact]
        public void WarmUpProgressivelyBatchesSliceAndSingleVariantStaysUnwrapped()
        {
            var shader = Declared(new string[] { null }, new[] { "A", "B", "C" });
            ShaderWarmup.s_PrepareForTests = null;
            ShaderPassInfo.s_CallForTests = name =>
                "{\"shader\":\"" + name + "\",\"found\":true,\"known\":true,\"tags\":{},\"passes\":[{\"name\":\"\",\"tags\":{}}]}";
            int flushes = 0;
            var sent = new List<string>();
            ShaderWarmup.s_FlushForTests = () => flushes++;
            ShaderWarmup.s_SendForTests = sent.Add;

            var c = new ShaderVariantCollection();
            c.Add(V(shader, PassType.Normal, "A"));
            c.Add(V(shader, PassType.Normal, "B"));
            c.Add(V(shader, PassType.Normal, "C"));

            // Slice of 2 -> single flush + single batched RPC containing 2 items.
            Assert.False(c.WarmUpProgressively(2));
            Assert.Equal(2, c.warmedUpVariantCount);
            Assert.Equal(1, flushes);
            Assert.Single(sent);
            using (var first = JsonDocument.Parse(sent[0]))
            {
                var field = first.RootElement.GetProperty("shader").GetString();
                Assert.StartsWith(ShaderWarmup.BatchShaderPrefix, field, StringComparison.Ordinal);
                using var arr = JsonDocument.Parse(field.Substring(ShaderWarmup.BatchShaderPrefix.Length));
                Assert.Equal(2, arr.RootElement.GetArrayLength());
            }

            // Remaining 1 variant -> single flush + unwrapped single-variant RPC (no batch wrapper).
            Assert.True(c.WarmUpProgressively(5));
            Assert.True(c.isWarmedUp);
            Assert.Equal(3, c.warmedUpVariantCount);
            Assert.Equal(2, flushes);
            Assert.Equal(2, sent.Count);
            using (var second = JsonDocument.Parse(sent[1]))
            {
                Assert.Equal(shader.name, second.RootElement.GetProperty("shader").GetString());
                Assert.False(second.RootElement.GetProperty("all_variants").GetBoolean());
            }

            // Control: if the batched native send throws, warmedUpVariantCount does not advance.
            c.Clear();
            c.Add(V(shader, PassType.Normal, "A"));
            c.Add(V(shader, PassType.Normal, "B"));
            ShaderWarmup.s_SendForTests = _ => throw new InvalidOperationException("simulated batch failure");
            Assert.Throws<InvalidOperationException>(() => c.WarmUp());
            Assert.Equal(0, c.warmedUpVariantCount);
            Assert.False(c.isWarmedUp);
        }

        [Fact]
        public void WarmingUpCountsVariantsAndAnyChangeMakesThemCold()
        {
            var shader = Declared(new string[] { null }, new[] { "A", "B", "C" });
            var c = new ShaderVariantCollection();
            Assert.True(c.WarmUpProgressively(1));
            Assert.False(c.isWarmedUp);
            foreach (var k in new[] { "A", "B", "C" }) c.Add(V(shader, PassType.Normal, k));
            Assert.False(c.WarmUpProgressively(2));
            Assert.False(c.WarmUpProgressively(0));
            Assert.False(c.WarmUpProgressively(-1));
            Assert.Equal("1 3 2 False", State(c));
            Assert.True(c.WarmUpProgressively(100));
            Assert.Equal("1 3 3 True", State(c));
            Assert.True(c.WarmUpProgressively(1));
            // A change that does nothing keeps the warm state; one that does makes all cold.
            Assert.False(c.Add(V(shader, PassType.Normal, "A")));
            Assert.Equal("1 3 3 True", State(c));
            Assert.True(c.Add(V(shader, PassType.Normal, "A", "B")));
            Assert.Equal("1 4 0 False", State(c));
            c.WarmUp();
            Assert.True(c.Remove(V(shader, PassType.Normal, "B", "A")));
            Assert.Equal("1 3 0 False", State(c));
            c.WarmUp();
            var copy = (ShaderVariantCollection)Object.Instantiate(c);
            Assert.Equal("1 3 0 False", State(copy));
            Assert.True(copy.Contains(V(shader, PassType.Normal, "C")));
            copy.Clear();
            Assert.Equal("1 3 3 True", State(c));
        }

        [Fact]
        public void AnAssetKeepsItsKeywordsAsWrittenAndCountsMissingShaders()
        {
            var shader = Declared(new string[] { null, "FORWARDBASE" }, new[] { "PLAIN_ON", "RED_ON", "DIRECTIONAL", "BLUE_ON" });
            var standard = Declared(new[] { "FORWARDBASE" }, new[] { "DIRECTIONAL" });
            var resolver = new Resolver();
            resolver.Objects[("c12632d3c5d2d835ebafe44796be05fb", 4800000)] = shader;
            resolver.Objects[("0000000000000000f000000000000000", 46)] = standard;
            var c = Read<ShaderVariantCollection>(@"--- !u!200 &20000000
ShaderVariantCollection:
  m_Name: Authored
  m_Shaders:
  - first: {fileID: 46, guid: 0000000000000000f000000000000000, type: 0}
    second:
      variants: []
  - first: {fileID: 4800000, guid: c12632d3c5d2d835ebafe44796be05fb, type: 3}
    second:
      variants:
      - keywords: RED_ON PLAIN_ON
        passType: 0
      - keywords:
        passType: 0
      - keywords: RED_ON PLAIN_ON
        passType: 0
      - keywords: PLAIN_ON RED_ON
        passType: 0
      - keywords: DIRECTIONAL BLUE_ON
        passType: 4
  - first: {fileID: 4800000, guid: 0123456789abcdef0123456789abcdef, type: 3}
    second:
      variants:
      - keywords:
        passType: 0
      - keywords: A B
        passType: 4
", resolver);
            Assert.Equal("3 6 0 False", State(c));
            Assert.True(c.Contains(V(shader, PassType.Normal, "RED_ON", "PLAIN_ON")));
            Assert.True(c.Contains(V(shader, PassType.Normal, "NOPE")));
            Assert.False(c.Contains(V(shader, PassType.ForwardBase, "DIRECTIONAL", "BLUE_ON")));
            Assert.False(c.Contains(V(standard, PassType.ForwardBase)));
            // The sorted one goes; the one written out of order stays (no query names it).
            Assert.True(c.Remove(V(shader, PassType.Normal, "PLAIN_ON", "RED_ON")));
            Assert.False(c.Remove(V(shader, PassType.Normal, "PLAIN_ON", "RED_ON")));
            Assert.Equal("3 5 0 False", State(c));
            c.WarmUp();
            Assert.Equal("3 5 5 True", State(c));
        }

        [Fact]
        public void VariantKeywordsMustBelongToOnePassAndOneChoicePerSet()
        {
            var shader = Declared(new string[] { null }, new[] { "A", "B", "C", "OTHER" });
            m_Declarations[shader.name] = JsonSerializer.Serialize(new
            {
                found = true, subshaders_known = true, keywords_known = true,
                keywords = new[] { "A", "B", "C", "OTHER" }.Select(name => new { name, local = false, dynamic = false }),
                subshaders = new[] { new { tags = new string[0][], passes = new[] {
                    new { name = "", tags = new string[0][], keyword_sets = new[] { new[] { "_", "A", "B" } } },
                    new { name = "", tags = new string[0][], keyword_sets = new[] { new[] { "_", "C" } } },
                    new { name = "", tags = new[] { new[] { "LIGHTMODE", "FORWARDBASE" } }, keyword_sets = new[] { new[] { "OTHER" } } },
                } } },
            });
            foreach (var keys in new[] { new string[0], new[] { "A" }, new[] { "B" }, new[] { "C" }, new[] { "_" }, new[] { "", "", null } })
                new ShaderVariantCollection.ShaderVariant(shader, PassType.Normal, keys);
            foreach (var keys in new[] { new[] { "A", "B" }, new[] { "A", "C" }, new[] { "_", "A" }, new[] { "A", "A" }, new[] { "OTHER" } })
                Assert.Equal($"passed shader keyword variant not found in shader {shader.name} pass type 0",
                    Assert.Throws<ArgumentException>(() => new ShaderVariantCollection.ShaderVariant(shader, PassType.Normal, keys)).Message);
            new ShaderVariantCollection.ShaderVariant(shader, PassType.ForwardBase, "OTHER");
            Assert.Throws<ArgumentException>(() => new ShaderVariantCollection.ShaderVariant(shader, PassType.ForwardBase, "A"));
        }

        [Fact]
        public void TheVariantConstructorChecksWhatTheDeclarationsTell()
        {
            var shader = Declared(new[] { null, "FORWARDBASE", "SHADOWCASTER" }, new[] { "PLAIN_ON", "RED_ON", "DIRECTIONAL", "SHADOWS_DEPTH" });
            var made = new ShaderVariantCollection.ShaderVariant(shader, PassType.Normal, "RED_ON", "PLAIN_ON");
            Assert.Equal(new[] { "RED_ON", "PLAIN_ON" }, made.keywords);
            Assert.Null(new ShaderVariantCollection.ShaderVariant(shader, PassType.ShadowCaster, null).keywords);
            new ShaderVariantCollection.ShaderVariant(shader, PassType.Normal, "");
            new ShaderVariantCollection.ShaderVariant(shader, PassType.ForwardBase);
            string Fails(Shader s, PassType p, params string[] k) =>
                Assert.Throws<ArgumentException>(() => new ShaderVariantCollection.ShaderVariant(s, p, k)).Message;
            Assert.Equal("null shader", Fails(null, PassType.Normal));
            Assert.Equal($"shader {shader.name} does not have pass type 10", Fails(shader, PassType.Deferred));
            Assert.Equal($"shader {shader.name} does not have pass type 14", Fails(shader, PassType.ScriptableRenderPipelineDefaultUnlit));
            Assert.Equal($"passed shader keyword variant not found in shader {shader.name} pass type 0", Fails(shader, PassType.Normal, "NOPE"));
            Assert.Equal($"passed shader keyword variant not found in shader {shader.name} pass type 0", Fails(shader, PassType.Normal, "RED_ON", "RED_ON"));
            Assert.Equal($"passed shader keyword variant not found in shader {shader.name} pass type 0", Fails(shader, PassType.Normal, "RED_ON PLAIN_ON"));
            // Unknown declarations check nothing but the shader.
            var unknown = Declared(new string[] { null }, new string[0], known: false);
            new ShaderVariantCollection.ShaderVariant(unknown, PassType.Deferred, "NOPE", "NOPE");
            // A render pipeline's light mode is ScriptableRenderPipeline.
            var srp = Declared(new[] { "UniversalForward", "SRPDefaultUnlit" }, new string[0]);
            new ShaderVariantCollection.ShaderVariant(srp, PassType.ScriptableRenderPipeline);
            new ShaderVariantCollection.ShaderVariant(srp, PassType.ScriptableRenderPipelineDefaultUnlit);
            Assert.Equal($"shader {srp.name} does not have pass type 0", Fails(srp, PassType.Normal));
        }
    }
}

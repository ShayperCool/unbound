using System;
using System.Collections.Generic;
using System.Reflection;
using Unbound.Runtime;
using UnityEngine;
using UnityEngine.Rendering;
using Xunit;

namespace Unbound.Tests
{
    [CollectionDefinition("RenderSettings state", DisableParallelization = true)]
    public class RenderSettingsStateCollection { }

    /// <summary>
    /// <c>unity_IndirectSpecColor</c> against the Editor's values
    /// (tests/projects/indirectspec/Reference/unity-6000.0.71f1/{linear,gamma}.jsonl, the
    /// <c>dump unity_IndirectSpecColor</c> records). The scene has no serialized
    /// <c>m_IndirectSpecularColor</c>; its lighting data's <c>m_BakedAmbientProbeInLinear</c> DC
    /// term is <see cref="L0"/> (offline parse of the fixture's LightingData.asset, the input).
    /// </summary>
    [Collection("RenderSettings state")]
    public class IndirectSpecularColorTests
    {
        static readonly Color L0 = new Color(0.18028377f, 0.22571412f, 0.30692285f, 1f);
        const float Tolerance = 2e-5f; // analyze.py's predeclared tolerance

        /// <summary>The fixture's RenderSettings (serializedVersion 10: no m_IndirectSpecularColor;
        /// skybox material resolved via local id 1001, matching Main.unity's Default-Skybox).</summary>
        const string Version10 = @"RenderSettings:
  serializedVersion: 10
  m_Fog: 0
  m_AmbientSkyColor: {r: 0.25, g: 0.3, b: 0.4, a: 1}
  m_AmbientEquatorColor: {r: 0.2, g: 0.2, b: 0.2, a: 1}
  m_AmbientGroundColor: {r: 0.1, g: 0.08, b: 0.06, a: 1}
  m_AmbientIntensity: 1
  m_AmbientMode: 1
  m_SkyboxMaterial: {fileID: 1001}
  m_HaloTexture: {fileID: 0}
  m_DefaultReflectionMode: 0
  m_DefaultReflectionResolution: 128
  m_ReflectionBounces: 1
  m_ReflectionIntensity: 1
  m_CustomReflection: {fileID: 0}
  m_Sun: {fileID: 0}
";

        static string NoSkybox(string yaml) => yaml.Replace("m_SkyboxMaterial: {fileID: 1001}", "m_SkyboxMaterial: {fileID: 0}");

        static string Explicit(string color) => Version10.Replace("serializedVersion: 10", "serializedVersion: 9")
            + $"  m_IndirectSpecularColor: {color}\n";

        static readonly ObjectRef ProjectBake = new ObjectRef(112000000, "cd1e7cf349cac13319b42bd6b2033b3d", 2);
        static readonly ObjectRef BuiltinData = new ObjectRef(112000000, "0000000000000000f000000000000000", 0);

        static SphericalHarmonicsL2 Probe(Color dc)
        {
            var sh = new SphericalHarmonicsL2();
            sh[0, 0] = dc.r; sh[1, 0] = dc.g; sh[2, 0] = dc.b;
            // Higher bands must not leak into the DC term.
            sh[0, 1] = 0.5f; sh[1, 4] = -0.25f; sh[2, 8] = 0.125f;
            return sh;
        }

        // ambientIntensity, reflectionIntensity, Native linear RGBA, Native gamma RGBA (settled ==
        // immediate in every setting).
        public static IEnumerable<object[]> Settings() => new[]
        {
            new object[] { 1f, 1f, new[] { 0.18028377f, 0.225714117f, 0.306922853f, 1f }, new[] { 0.461695135f, 0.5124164f, 0.589933038f, 1f } },
            new object[] { 1f, 0.25f, new[] { 0.0450709425f, 0.05642853f, 0.07673071f, 0.25f }, new[] { 0.234985322f, 0.2634517f, 0.3069564f, 0.25f } },
            new object[] { 0.5f, 1f, new[] { 0.18028377f, 0.225714117f, 0.306922853f, 1f }, new[] { 0.461695135f, 0.5124164f, 0.589933038f, 1f } },
            new object[] { 0.5f, 0.25f, new[] { 0.0450709425f, 0.05642853f, 0.07673071f, 0.25f }, new[] { 0.234985322f, 0.2634517f, 0.3069564f, 0.25f } },
        };

        [Theory]
        [MemberData(nameof(Settings))]
        public void WithoutASerializedColorItIsTheBakedSkyboxDCAsTheEditorGivesIt(float ambient, float reflection, float[] linear, float[] gamma)
        {
            using var state = new State();
            var scene = state.Scene(Version10, ProjectBake, Probe(L0));
            state.Activate(scene);
            RenderSettings.ambientIntensity = ambient;
            RenderSettings.reflectionIntensity = reflection;
            AssertNear(linear, RenderSettings.IndirectSpecularGlobal(true), "linear");
            AssertNear(gamma, RenderSettings.IndirectSpecularGlobal(false), "gamma");
        }

        [Fact]
        public void RejectedCandidatesAreFarFromTheResult()
        {
            // The negative controls of the witness: ambient scaling (a 0.5) and, in gamma, encoding
            // before scaling or not encoding at all (values of those candidates at a 0.5, r 0.25).
            using var state = new State();
            state.Activate(state.Scene(Version10, ProjectBake, Probe(L0)));
            RenderSettings.ambientIntensity = 0.5f;
            RenderSettings.reflectionIntensity = 0.25f;
            var linear = RenderSettings.IndirectSpecularGlobal(true);
            var gamma = RenderSettings.IndirectSpecularGlobal(false);
            Assert.True(Mathf.Abs(linear.x - 0.0225354713f) > 0.02f, "ambient-scaled candidate");
            Assert.True(Mathf.Abs(gamma.x - 0.115423784f) > 0.1f, "encode-then-scale candidate"); // sRGB(L0.r) * 0.25
            Assert.True(Mathf.Abs(gamma.x - 0.0450709425f) > 0.1f, "unencoded candidate");
        }

        [Fact]
        public void MeasuredReleaseIgnoresLegacySerializedIndirectSpecularColor()
        {
            // Measured on Unity 6000.0.71f1 (V9NoData and V9WithData, both color spaces):
            // serialized m_IndirectSpecularColor is ignored.
            using var release = UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Measured);
            using var state = new State();
            state.Activate(state.Scene(Explicit("{r: 0.9, g: 0.4, b: 0.1, a: 1}"), ProjectBake, Probe(L0)));
            RenderSettings.reflectionIntensity = 0.25f;
            AssertNear(new[] { 0.0450709425f, 0.05642853f, 0.07673071f, 0.25f }, RenderSettings.IndirectSpecularGlobal(true), "v9 with bake linear");
            AssertNear(new[] { 0.234985322f, 0.2634517f, 0.3069564f, 0.25f }, RenderSettings.IndirectSpecularGlobal(false), "v9 with bake gamma");

            state.Activate(state.Scene(Explicit("{r: 0.9, g: 0.4, b: 0.1, a: 1}"), default, null));
            RenderSettings.reflectionIntensity = 0.5f;
            AssertNear(new[] { 0f, 0f, 0f, 0.5f }, RenderSettings.IndirectSpecularGlobal(true), "v9 unbaked linear");
            AssertNear(new[] { 0f, 0f, 0f, 0.5f }, RenderSettings.IndirectSpecularGlobal(false), "v9 unbaked gamma");
        }

        [Fact]
        public void UnmeasuredReleaseKeepsLegacySerializedIndirectSpecularColor()
        {
            using var release = UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Unmeasured);
            using var state = new State();
            state.Activate(state.Scene(Explicit("{r: 0.44657898, g: 0.4964133, b: 0.5748178, a: 0.75}"), ProjectBake, Probe(L0)));
            RenderSettings.reflectionIntensity = 0.25f;
            RenderSettings.ambientIntensity = 0.5f;
            // GammaToLinearSpace of each channel (exact sRGB), alpha as serialized.
            AssertNear(new[] { 0.167883681f, 0.210736356f, 0.289941199f, 0.75f }, RenderSettings.IndirectSpecularGlobal(true), "linear");
            AssertNear(new[] { 0.44657898f, 0.4964133f, 0.5748178f, 0.75f }, RenderSettings.IndirectSpecularGlobal(false), "gamma");

            state.Activate(state.Scene(Explicit("{r: 0, g: 0, b: 0, a: 1}"), ProjectBake, Probe(L0)));
            AssertNear(new[] { 0f, 0f, 0f, 1f }, RenderSettings.IndirectSpecularGlobal(true), "explicit black linear");
            AssertNear(new[] { 0f, 0f, 0f, 1f }, RenderSettings.IndirectSpecularGlobal(false), "explicit black gamma");
        }

        [Fact]
        public void UnbakedSceneWithSkyboxUsesZeroRgbAndReflectionIntensityAlpha()
        {
            using var state = new State();
            foreach (var (reference, probe) in new (ObjectRef, SphericalHarmonicsL2?)[] { (default, null), (ProjectBake, null) })
            {
                state.Activate(state.Scene(Version10, reference, probe));
                RenderSettings.reflectionIntensity = 0.5f;
                AssertNear(new[] { 0f, 0f, 0f, 0.5f }, RenderSettings.IndirectSpecularGlobal(true), $"linear {reference.Guid}");
                AssertNear(new[] { 0f, 0f, 0f, 0.5f }, RenderSettings.IndirectSpecularGlobal(false), $"gamma {reference.Guid}");
            }
        }

        [Fact]
        public void BuiltinLightingDataAndInlineSerializedProbeProvideIndirectSpecularDC()
        {
            using var state = new State();
            // Built-in LightingDataAsset probe (measured on Unity 6000.0.71f1: BuiltinData).
            state.Activate(state.Scene(Version10, BuiltinData, Probe(L0)));
            RenderSettings.ambientMode = AmbientMode.Flat;
            AssertNear(new[] { 0.18028377f, 0.225714117f, 0.306922853f, 1f }, RenderSettings.IndirectSpecularGlobal(true), "builtin linear");
            AssertNear(new[] { 0.461695135f, 0.5124164f, 0.589933038f, 1f }, RenderSettings.IndirectSpecularGlobal(false), "builtin gamma");

            // Inline built-scene m_AmbientProbe (AssetBundle scene without LightingDataAsset).
            var serialized = Version10 + "  m_AmbientProbe:\n    sh[ 0]: 0.18028377\n    sh[ 9]: 0.22571412\n    sh[18]: 0.30692285\n";
            state.Activate(state.Scene(serialized, default, null));
            RenderSettings.ambientMode = AmbientMode.Flat;
            RenderSettings.reflectionIntensity = 0.5f;
            AssertNear(new[] { 0.090141885f, 0.11285706f, 0.15346143f, 0.5f }, RenderSettings.IndirectSpecularGlobal(true), "inline serialized linear");
            AssertNear(new[] { 0.3320842f, 0.370082f, 0.428154f, 0.5f }, RenderSettings.IndirectSpecularGlobal(false), "inline serialized gamma");
        }

        [Fact]
        public void AppliesAcrossAllAmbientAndReflectionModesAndStoredProbeSources()
        {
            // Measured on Unity 6000.0.71f1 across Flat, Skybox, Trilight, Custom ambient modes,
            // Skybox & Custom defaultReflectionMode, DynamicGI.UpdateEnvironment, and script-assigned
            // RenderSettings.ambientProbe (precedence: Custom > Environment > Baked > Serialized).
            using var state = new State();
            state.Activate(state.Scene(Version10, ProjectBake, Probe(L0)));
            var expectedLinear = new[] { 0.18028377f, 0.225714117f, 0.306922853f, 1f };
            var expectedGamma = new[] { 0.461695135f, 0.5124164f, 0.589933038f, 1f };

            foreach (var reflMode in new[] { DefaultReflectionMode.Skybox, DefaultReflectionMode.Custom })
            {
                RenderSettings.defaultReflectionMode = reflMode;
                foreach (var ambMode in new[] { AmbientMode.Skybox, AmbientMode.Trilight, AmbientMode.Flat, AmbientMode.Custom })
                {
                    RenderSettings.ambientMode = ambMode;
                    AssertNear(expectedLinear, RenderSettings.IndirectSpecularGlobal(true), $"{reflMode}/{ambMode} linear");
                    AssertNear(expectedGamma, RenderSettings.IndirectSpecularGlobal(false), $"{reflMode}/{ambMode} gamma");
                }
            }

            // DynamicGI.UpdateEnvironment probe overrides baked probe.
            var env = Probe(new Color(0.127318f, 0.134148f, 0.121079f, 1f));
            RenderSettings.SetEnvironmentProbe(env);
            RenderSettings.reflectionIntensity = 0.5f;
            AssertNear(new[] { 0.063659f, 0.067074f, 0.0605395f, 0.5f }, RenderSettings.IndirectSpecularGlobal(true), "UpdateEnvironment linear");

            // Script-assigned RenderSettings.ambientProbe overrides environment probe even in Flat mode.
            RenderSettings.ambientMode = AmbientMode.Flat;
            RenderSettings.ambientProbe = Probe(new Color(0.8f, 0.1f, 0.05f, 1f));
            AssertNear(new[] { 0.4f, 0.05f, 0.025f, 0.5f }, RenderSettings.IndirectSpecularGlobal(true), "customProbe refl0.5 linear");
            AssertNear(new[] { 0.665185f, 0.247801f, 0.171844f, 0.5f }, RenderSettings.IndirectSpecularGlobal(false), "customProbe refl0.5 gamma");
            RenderSettings.reflectionIntensity = 1f;
            AssertNear(new[] { 0.8f, 0.1f, 0.05f, 1f }, RenderSettings.IndirectSpecularGlobal(true), "customProbe refl1 linear");
            AssertNear(new[] { 0.906332f, 0.349190f, 0.247801f, 1f }, RenderSettings.IndirectSpecularGlobal(false), "customProbe refl1 gamma");
        }

        [Fact]
        public void NullSkyboxAlwaysReturnsOpaqueBlackRegardlessOfProbeOrReflectionSettings()
        {
            // Measured on Unity 6000.0.71f1 (MainNullSky and runtime RenderSettings.skybox = null).
            using var state = new State();
            state.Activate(state.Scene(NoSkybox(Version10), ProjectBake, Probe(L0)));
            RenderSettings.reflectionIntensity = 0.5f;
            AssertNear(new[] { 0f, 0f, 0f, 1f }, RenderSettings.IndirectSpecularGlobal(true), "serialized null skybox linear");
            AssertNear(new[] { 0f, 0f, 0f, 1f }, RenderSettings.IndirectSpecularGlobal(false), "serialized null skybox gamma");

            state.Activate(state.Scene(Version10, ProjectBake, Probe(L0)));
            var origSky = RenderSettings.skybox;
            Assert.NotNull(origSky);
            RenderSettings.ambientMode = AmbientMode.Flat;
            RenderSettings.ambientProbe = Probe(new Color(0.8f, 0.1f, 0.05f, 1f));
            RenderSettings.reflectionIntensity = 0.5f;

            RenderSettings.skybox = null;
            AssertNear(new[] { 0f, 0f, 0f, 1f }, RenderSettings.IndirectSpecularGlobal(true), "runtime null skybox drmSkybox");
            RenderSettings.defaultReflectionMode = DefaultReflectionMode.Custom;
            AssertNear(new[] { 0f, 0f, 0f, 1f }, RenderSettings.IndirectSpecularGlobal(true), "runtime null skybox drmCustom");

            // Restoring skybox immediately restores the stored probe's indirect specular color.
            RenderSettings.skybox = origSky;
            AssertNear(new[] { 0.4f, 0.05f, 0.025f, 0.5f }, RenderSettings.IndirectSpecularGlobal(true), "restored skybox linear");
            AssertNear(new[] { 0.665185f, 0.247801f, 0.171844f, 0.5f }, RenderSettings.IndirectSpecularGlobal(false), "restored skybox gamma");
        }

        [Fact]
        public void EachSceneUsesOnlyItsOwnLightingData()
        {
            using var state = new State();
            var other = new Color(0.05f, 0.1f, 0.2f, 1f);
            var a = state.Scene(Version10, ProjectBake, Probe(L0));
            state.Activate(a);
            RenderSettings.reflectionIntensity = 0.25f;
            // An additive scene's lighting data does not touch the active scene's source.
            var b = state.Scene(Version10, new ObjectRef(112000000, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", 2), Probe(other));
            var c = state.Scene(Version10, default, null);
            AssertNear(new[] { 0.0450709425f, 0.05642853f, 0.07673071f, 0.25f }, RenderSettings.IndirectSpecularGlobal(true), "a, additive loaded");

            state.Activate(b);
            AssertNear(new[] { 0.05f, 0.1f, 0.2f, 1f }, RenderSettings.IndirectSpecularGlobal(true), "b, its own bake and settings");
            state.Activate(c);
            AssertNear(new[] { 0f, 0f, 0f, 1f }, RenderSettings.IndirectSpecularGlobal(true), "c, no bake: not a's or b's");
            // Back to a: its script-set reflectionIntensity and its own source are restored.
            state.Activate(a);
            AssertNear(new[] { 0.0450709425f, 0.05642853f, 0.07673071f, 0.25f }, RenderSettings.IndirectSpecularGlobal(true), "a restored");
        }

        [Fact]
        public void ASceneLoadedBesideTheActiveOneKeepsItsLightingEnvironmentToItself()
        {
            // The Unity 6000.0.71f1 Editor, tests/projects/realtimegi *-plus-*: the ambient
            // probe and the default reflection are those of the active scene's lighting data; a
            // scene loaded beside it (here one without lighting data) changes neither until it
            // is the active one, and the first scene's are back with it.
            using var state = new State();
            var first = state.Scene(Version10, default, null);
            state.Activate(first);
            var probe = Probe(L0);
            var sky = new Cubemap(4, TextureFormat.RGBA32, false);
            try
            {
                RenderSettings.s_BakedProbe = probe;
                RenderSettings.s_BakedReflection = sky;
                RenderSettings.ambientMode = AmbientMode.Custom;
                var added = state.Scene(Version10, default, null);
                RenderSettings.ReadLightingData(default, state.ResolverOf(added), firstScene: false);
                Assert.Equal(probe, RenderSettings.ambientProbe);
                Assert.Same(sky, ReflectionProbe.defaultTexture);
                state.Activate(added);
                RenderSettings.ambientMode = AmbientMode.Custom;
                Assert.Equal(new SphericalHarmonicsL2(), RenderSettings.ambientProbe);
                Assert.Equal("UnityBlackCube", ReflectionProbe.defaultTexture.name);
                state.Activate(first);
                Assert.Equal(probe, RenderSettings.ambientProbe);
                Assert.Same(sky, ReflectionProbe.defaultTexture);
                // The first scene's lighting data read again while the other is in effect
                // waits for its scene as well, and replaces its saved probe/reflection/indirect
                // specular once reactivated.
                state.Activate(added);
                RenderSettings.ReadLightingData(default, state.ResolverOf(first), firstScene: false);
                Assert.Equal("UnityBlackCube", ReflectionProbe.defaultTexture.name);
                state.Activate(first);
                Assert.Equal(new SphericalHarmonicsL2(), RenderSettings.ambientProbe);
                Assert.Equal("UnityBlackCube", ReflectionProbe.defaultTexture.name);
                AssertNear(new[] { 0f, 0f, 0f, 1f }, RenderSettings.IndirectSpecularGlobal(true), "first cleared while inactive");
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(sky);
            }
        }

        [Fact]
        public void SettingsReadWithoutASceneClearPriorBakedProbe()
        {
            using var state = new State();
            state.Activate(state.Scene(Version10, ProjectBake, Probe(L0)));
            var resolver = new LoadedFile();
            resolver.Objects[1001] = state.Sky;
            RenderSettings.SceneLoaded(null, UnityEngine.Tests.TestYaml.DocumentBody(Version10), resolver);
            AssertNear(new[] { 0f, 0f, 0f, 1f }, RenderSettings.IndirectSpecularGlobal(true), "sceneless settings");
        }

        [Fact]
        public void ReadingTheScenesLightingDataAgainReplacesItsSource()
        {
            using var state = new State();
            var scene = state.Scene(Version10, ProjectBake, Probe(L0));
            state.Activate(scene);
            // No lighting data reference: returns before the native side, the old source is gone.
            RenderSettings.ReadLightingData(default, state.ResolverOf(scene), firstScene: false);
            AssertNear(new[] { 0f, 0f, 0f, 1f }, RenderSettings.IndirectSpecularGlobal(true), "after re-read");
        }

        [Fact]
        public void TheShaderGlobalIsThisValue()
        {
            using var state = new State();
            state.Activate(state.Scene(Version10, ProjectBake, Probe(L0)));
            RenderSettings.reflectionIntensity = 0.25f;
            var globals = new List<(string Name, Vector4 Value)>();
            LightingGlobals.Collect(globals, new List<string>());
            var expected = RenderSettings.IndirectSpecularGlobal(QualitySettings.activeColorSpace == ColorSpace.Linear);
            Assert.Contains(globals, g => g.Name == "unity_IndirectSpecColor" && g.Value == expected);
        }

        static void AssertNear(float[] expected, Vector4 actual, string what)
        {
            for (int i = 0; i < 4; i++)
                Assert.True(Mathf.Abs(expected[i] - actual[i]) <= Tolerance, $"{what}[{i}]: expected {expected[i]} got {actual[i]}");
        }

        /// <summary>Saves every RenderSettings static (its per-scene records included) and the halo
        /// global its reader sets, and puts them back.</summary>
        /// <summary>The RenderSettings of a new scene of an earlier release.</summary>
        const string EarlierDefault = @"RenderSettings:
  serializedVersion: 9
  m_AmbientMode: 0
  m_SkyboxMaterial: {fileID: 10304, guid: 0000000000000000f000000000000000, type: 0}
  m_DefaultReflectionMode: 0
  m_DefaultReflectionResolution: 128
  m_Sun: {fileID: 0}
";

        /// <summary>A scene file holding one directional light with these angles of its own,
        /// under a parent turned about the vertical when <paramref name="parentTurn"/> is not 0.</summary>
        static LoadedFile FileWithSun(Vector3 angles, float parentTurn, List<GameObject> made, float intensity = 1f, LoadedFile file = null, long id = 1)
        {
            file ??= new LoadedFile();
            var sun = new GameObject("Sun");
            made.Add(sun);
            var light = sun.AddComponent<Light>();
            light.type = LightType.Directional;
            light.intensity = intensity;
            if (parentTurn != 0f)
            {
                var parent = new GameObject("Turned");
                made.Add(parent);
                parent.transform.rotation = Quaternion.Euler(0f, parentTurn, 0f);
                sun.transform.SetParent(parent.transform, false);
            }
            sun.transform.localRotation = Quaternion.Euler(angles);
            file.Objects[id] = light;
            return file;
        }

        [Fact]
        public void AnEarlierReleasesDefaultSceneIsKnownByItsSettingsVersionAndItsSunsOwnAngles()
        {
            // The Unity 6000.0.71f1 Editor, tests/projects/realtimegi legacy*, currentdefault and
            // `--color-space gamma`: a scene without lighting data takes the built-in one when
            // its RenderSettings are an earlier release's with a new scene's environment, in a
            // linear project. The sun's own angles count (legacychildsun: under a turned parent),
            // not its color or intensity (legacydimsun).
            var body = UnityEngine.Tests.TestYaml.DocumentBody(EarlierDefault);
            var current = UnityEngine.Tests.TestYaml.DocumentBody(EarlierDefault.Replace("serializedVersion: 9", "serializedVersion: 10"));
            var made = new List<GameObject>();
            var colorSpace = QualitySettings.s_ColorSpace;
            try
            {
                QualitySettings.s_ColorSpace = ColorSpace.Linear;
                var defaultAngles = new Vector3(50f, -30f, 0f);
                Assert.True(RenderSettings.EarlierDefaultEnvironment(body, FileWithSun(defaultAngles, 0f, made)));
                Assert.True(RenderSettings.EarlierDefaultEnvironment(body, FileWithSun(defaultAngles, 90f, made)));
                Assert.True(RenderSettings.EarlierDefaultEnvironment(body, FileWithSun(defaultAngles, 0f, made, intensity: 0.3f)));
                Assert.False(RenderSettings.EarlierDefaultEnvironment(body, FileWithSun(new Vector3(20f, 40f, 0f), 0f, made)));
                // The default direction reached through a parent is not the default scene's light.
                Assert.False(RenderSettings.EarlierDefaultEnvironment(body, FileWithSun(new Vector3(50f, -120f, 0f), 90f, made)));
                Assert.False(RenderSettings.EarlierDefaultEnvironment(body, new LoadedFile()));
                Assert.False(RenderSettings.EarlierDefaultEnvironment(current, FileWithSun(defaultAngles, 0f, made)));
                QualitySettings.s_ColorSpace = ColorSpace.Gamma;
                Assert.False(RenderSettings.EarlierDefaultEnvironment(body, FileWithSun(defaultAngles, 0f, made)));
            }
            finally
            {
                QualitySettings.s_ColorSpace = colorSpace;
                foreach (var go in made) UnityEngine.Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void AnEarlierReleasesDefaultSceneHasTheSunItsSettingsNameElseItsBrightestLight()
        {
            // tests/projects/realtimegi legacytwosuns (the default light the brighter of two:
            // the built-in lighting data), legacytwosunsturned (the turned one the brighter:
            // none) and legacynamedsun (the dimmer, turned one named as the sun: none).
            var body = UnityEngine.Tests.TestYaml.DocumentBody(EarlierDefault);
            var named = UnityEngine.Tests.TestYaml.DocumentBody(EarlierDefault.Replace("m_Sun: {fileID: 0}", "m_Sun: {fileID: 2}"));
            var made = new List<GameObject>();
            var colorSpace = QualitySettings.s_ColorSpace;
            try
            {
                QualitySettings.s_ColorSpace = ColorSpace.Linear;
                var defaultAngles = new Vector3(50f, -30f, 0f);
                var turned = new Vector3(20f, 40f, 0f);
                LoadedFile Two(float defaultIntensity, float turnedIntensity) =>
                    FileWithSun(turned, 0f, made, turnedIntensity, FileWithSun(defaultAngles, 0f, made, defaultIntensity), id: 2);
                Assert.True(RenderSettings.EarlierDefaultEnvironment(body, Two(1f, 0.3f)));
                Assert.False(RenderSettings.EarlierDefaultEnvironment(body, Two(0.3f, 1f)));
                Assert.False(RenderSettings.EarlierDefaultEnvironment(named, Two(1f, 0.3f)));
            }
            finally
            {
                QualitySettings.s_ColorSpace = colorSpace;
                foreach (var go in made) UnityEngine.Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void AnEarlierReleasesDefaultSceneIsLeftAloneWhenNeitherEnvironmentPartIsBaked()
        {
            // tests/projects/realtimegi legacydefault-noambientbaking and -noreflectionbaking
            // (one of SupportedRenderingFeatures' two off: the built-in lighting data still)
            // and legacydefault-nobaking (both off: no lighting data).
            var body = UnityEngine.Tests.TestYaml.DocumentBody(EarlierDefault);
            var made = new List<GameObject>();
            var colorSpace = QualitySettings.s_ColorSpace;
            var features = SupportedRenderingFeatures.active;
            try
            {
                QualitySettings.s_ColorSpace = ColorSpace.Linear;
                var file = FileWithSun(new Vector3(50f, -30f, 0f), 0f, made);
                SupportedRenderingFeatures.active = new SupportedRenderingFeatures { ambientProbeBaking = false };
                Assert.True(RenderSettings.EarlierDefaultEnvironment(body, file));
                SupportedRenderingFeatures.active = new SupportedRenderingFeatures { defaultReflectionProbeBaking = false };
                Assert.True(RenderSettings.EarlierDefaultEnvironment(body, file));
                SupportedRenderingFeatures.active = new SupportedRenderingFeatures { ambientProbeBaking = false, defaultReflectionProbeBaking = false };
                Assert.False(RenderSettings.EarlierDefaultEnvironment(body, file));
            }
            finally
            {
                SupportedRenderingFeatures.active = features;
                QualitySettings.s_ColorSpace = colorSpace;
                foreach (var go in made) UnityEngine.Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void ASceneAsksForABakeWhenItHasNoLightingDataAndItsSettingSaysSo()
        {
            // Lightmapping.bakeOnSceneLoad IfMissingLightingData: the Editor bakes a scene it opens
            // without lighting data (Unbound with its own precompute of the realtime GI); one with
            // lighting data, or set to Never, is not baked.
            const string Settings = "LightmapSettings:\n  serializedVersion: 13\n  m_BakeOnSceneLoad: {0}\n  m_LightingDataAsset: {1}\n  m_LightingSettings: {{fileID: 0}}\n";
            static bool Asks(int bake, string data)
            {
                var body = UnityEngine.Tests.TestYaml.DocumentBody(string.Format(Settings, bake, data));
                return SceneSettings.AsksForBake(body, SceneSettings.LightingReferences(body).Data);
            }
            Assert.False(Asks(0, "{fileID: 0}"));
            Assert.False(Asks(1, "{fileID: 112000000, guid: cd1e7cf349cac13319b42bd6b2033b3d, type: 2}"));
            Assert.True(Asks(1, "{fileID: 0}"));
        }

        static int StubHits(string member)
        {
            foreach (var hit in Stubs.HitReport())
                if (hit.Key == member) return hit.Value;
            return 0;
        }

        [Fact]
        public void ASceneWithoutLightingDataIsNamedInAReleaseThatIsNotMeasured()
        {
            // Zero and black are what the Unity 6000.0.71f1 Editor gives; releases before Unity 6
            // bake the ambient probe and the sky's reflection by default (its upgrade guide), so
            // there Unbound says once that it gives none.
            const string Member = "A scene without lighting data";
            static int Hits() => StubHits(Member);
            using var state = new State();
            var release = ProjectInfo.UnityVersion;
            var logs = new List<string>();
            var previous = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = new Capture(logs);
            try
            {
                ProjectInfo.UnityVersion = "6000.0.71f1";
                int before = Hits();
                var measured = state.Scene(Version10, default, null);
                RenderSettings.ReadLightingData(default, state.ResolverOf(measured), firstScene: false);
                Assert.Equal(before, Hits());
                Assert.DoesNotContain(logs, l => l.Contains(Member));
                ProjectInfo.UnityVersion = "2022.3.62f1";
                var earlier = state.Scene(Version10, default, null);
                RenderSettings.ReadLightingData(default, state.ResolverOf(earlier), firstScene: false);
                Assert.Equal(before + 1, Hits());
                if (before == 0) Assert.Contains(logs, l => l.Contains(Member) && l.Contains("not measured"));
                // A scene with lighting data is not named.
                RenderSettings.ReadLightingData(ProjectBake, state.ResolverOf(earlier), firstScene: false);
                Assert.Equal(before + 1, Hits());
                // An earlier release's default scene is named there too: the measured rule
                // (the built-in lighting data) is the measured release's.
                var colorSpace = QualitySettings.s_ColorSpace;
                var made = new List<GameObject>();
                try
                {
                    QualitySettings.s_ColorSpace = ColorSpace.Linear;
                    var legacy = state.Scene(EarlierDefault, default, null);
                    FileWithSun(new Vector3(50f, -30f, 0f), 0f, made, file: state.ResolverOf(legacy));
                    Assert.True(RenderSettings.EarlierDefaultEnvironment(UnityEngine.Tests.TestYaml.DocumentBody(EarlierDefault), state.ResolverOf(legacy)));
                    RenderSettings.ReadLightingData(default, state.ResolverOf(legacy), firstScene: false);
                    Assert.Equal(before + 2, Hits());
                }
                finally
                {
                    QualitySettings.s_ColorSpace = colorSpace;
                    foreach (var go in made) UnityEngine.Object.DestroyImmediate(go);
                }
            }
            finally
            {
                Debug.unityLogger.logHandler = previous;
                ProjectInfo.UnityVersion = release;
            }
        }

        [Fact]
        public void UnresolvedLightingDataResolvesSilentlyAndUpgradesLegacyDefaultScenes()
        {
            using var state = new State();
            using var release = UnityEngine.Tests.TestRelease.Pin(UnityEngine.Tests.TestRelease.Measured);
            var colorSpace = QualitySettings.s_ColorSpace;
            var made = new List<GameObject>();
            var logs = new List<string>();
            var previous = Debug.unityLogger.logHandler;
            Debug.unityLogger.logHandler = new Capture(logs);
            var staleRef = new ObjectRef(112000002, "9dfd416195111dc46b09456ce5d2d7d8", 2);
            var builtinJson = "{\"name\":\"LightingData\",\"lightmapsMode\":0,\"ambientProbe\":[0.18,0,0,0,0,0,0,0,0,0.22,0,0,0,0,0,0,0,0,0.31,0,0,0,0,0,0,0,0],\"defaultReflection\":null,\"reflectionProbes\":[],\"lightmaps\":[],\"renderers\":[],\"lights\":[],\"probes\":null}";
            var called = new List<ObjectRef>();
            try
            {
                QualitySettings.s_ColorSpace = ColorSpace.Linear;
                RenderSettings.s_ReadLightingDataForTests = r =>
                {
                    called.Add(r);
                    if (r.FileId == 20201 && r.Guid == "0000000000000000f000000000000000") return builtinJson;
                    if (r.FileId == 112000009) throw new InvalidOperationException("corrupt lighting data");
                    return "null";
                };

                // Unity 6 scene with missing/stale LightingDataAsset: resolves to default silently.
                var current = state.Scene(Version10, default, null);
                var resolvedCurrent = RenderSettings.ReadLightingData(staleRef, state.ResolverOf(current), firstScene: false);
                Assert.True(resolvedCurrent.IsNull);
                Assert.Empty(logs);
                Assert.Null(RenderSettings.BakedEnvironment(state.ResolverOf(current)).Probe);

                // Earlier-release default scene with missing/stale LightingDataAsset: clears the
                // scene reference to null while internally loading the built-in LightingDataAsset
                // environment through EarlierDefaultEnvironment.
                called.Clear();
                var legacy = state.Scene(EarlierDefault, default, null);
                FileWithSun(new Vector3(50f, -30f, 0f), 0f, made, file: state.ResolverOf(legacy));
                var resolvedLegacy = RenderSettings.ReadLightingData(staleRef, state.ResolverOf(legacy), firstScene: false);
                Assert.True(resolvedLegacy.IsNull);
                Assert.Equal(2, called.Count);
                Assert.Equal(staleRef, called[0]);
                Assert.Equal(20201, called[1].FileId);
                Assert.Equal("0000000000000000f000000000000000", called[1].Guid);
                Assert.Empty(logs);
                var probe = RenderSettings.BakedEnvironment(state.ResolverOf(legacy)).Probe;
                Assert.True(probe.HasValue);
                Assert.Equal(0.18f, probe.Value[0, 0], 4);

                // Control: a genuine read error still logs a single warning and does not retry or upgrade.
                called.Clear();
                var broken = new ObjectRef(112000009, "9dfd416195111dc46b09456ce5d2d7d8", 2);
                var resolvedBroken = RenderSettings.ReadLightingData(broken, state.ResolverOf(legacy), firstScene: false);
                Assert.Equal(broken, resolvedBroken);
                Assert.Single(called);
                Assert.Single(logs);
                Assert.Contains("corrupt lighting data", logs[0]);
            }
            finally
            {
                RenderSettings.s_ReadLightingDataForTests = null;
                Debug.unityLogger.logHandler = previous;
                QualitySettings.s_ColorSpace = colorSpace;
                foreach (var go in made) UnityEngine.Object.DestroyImmediate(go);
            }
        }

        [Fact]
        public void DestroyedSkyboxAndReflectionIntensityBoundsMatchContract()
        {
            using var state = new State();
            var scene = state.Scene(Version10, ProjectBake, Probe(L0));
            state.Activate(scene);

            RenderSettings.reflectionIntensity = 0f;
            AssertNear(new[] { 0f, 0f, 0f, 0f }, RenderSettings.IndirectSpecularGlobal(true), "linear refl 0");
            AssertNear(new[] { 0f, 0f, 0f, 0f }, RenderSettings.IndirectSpecularGlobal(false), "gamma refl 0");

            RenderSettings.reflectionIntensity = 1.5f;
            AssertNear(
                new[] { L0[0] * 1.5f, L0[1] * 1.5f, L0[2] * 1.5f, 1.5f },
                RenderSettings.IndirectSpecularGlobal(true), "linear refl 1.5");
            AssertNear(
                new[] {
                    Mathf.LinearToGammaSpace(L0[0] * 1.5f),
                    Mathf.LinearToGammaSpace(L0[1] * 1.5f),
                    Mathf.LinearToGammaSpace(L0[2] * 1.5f),
                    1.5f,
                },
                RenderSettings.IndirectSpecularGlobal(false), "gamma refl 1.5");

            // Destroyed skybox behaves identically to null skybox -> (0, 0, 0, 1).
            var transientSky = new Material();
            RenderSettings.skybox = transientSky;
            UnityEngine.Object.DestroyImmediate(transientSky);
            AssertNear(new[] { 0f, 0f, 0f, 1f }, RenderSettings.IndirectSpecularGlobal(true), "destroyed skybox linear");
            AssertNear(new[] { 0f, 0f, 0f, 1f }, RenderSettings.IndirectSpecularGlobal(false), "destroyed skybox gamma");
        }

        [Fact]
        public void PendingAutoSkyboxProbeIsDeferredWhileDrawingOrInSkyRender()
        {
            using var state = new State();
            var scene = state.Scene(Version10, default, null);
            state.Activate(scene);
            RenderSettings.s_PendingAutoSkyboxProbe = true;

            bool prevDrawing = FrameBuilder.InDrawingFrame;
            bool prevSky = DynamicGI.InSkyRender;
            try
            {
                FrameBuilder.InDrawingFrame = true;
                AssertNear(new[] { 0f, 0f, 0f, 1f }, RenderSettings.IndirectSpecularGlobal(true), "in drawing frame");
                Assert.True(RenderSettings.s_PendingAutoSkyboxProbe);

                FrameBuilder.InDrawingFrame = false;
                DynamicGI.InSkyRender = true;
                AssertNear(new[] { 0f, 0f, 0f, 1f }, RenderSettings.IndirectSpecularGlobal(true), "in sky render");
                Assert.True(RenderSettings.s_PendingAutoSkyboxProbe);
            }
            finally
            {
                FrameBuilder.InDrawingFrame = prevDrawing;
                DynamicGI.InSkyRender = prevSky;
            }
        }

        sealed class Capture : ILogHandler
        {
            readonly List<string> m_Logs;
            internal Capture(List<string> logs) => m_Logs = logs;
            public void LogFormat(LogType type, UnityEngine.Object context, string format, params object[] args) => m_Logs.Add(string.Format(format, args));
            public void LogException(Exception exception, UnityEngine.Object context) => m_Logs.Add(exception.Message);
        }

        sealed class State : IDisposable
        {
            const BindingFlags Statics = BindingFlags.Static | BindingFlags.NonPublic | BindingFlags.Public;
            readonly List<(FieldInfo Field, object Value)> m_Fields = new List<(FieldInfo, object)>();
            readonly System.Collections.IDictionary m_Scenes;
            readonly List<(object Key, object Value)> m_SceneEntries = new List<(object, object)>();
            readonly Texture m_Halo = Shader.GetGlobalTexture("_HaloFalloff");
            readonly Dictionary<SceneData, LoadedFile> m_Resolvers = new Dictionary<SceneData, LoadedFile>();
            internal readonly Material Sky = new Material();

            internal State()
            {
                foreach (var f in typeof(RenderSettings).GetFields(Statics))
                    if (!f.IsInitOnly && !f.IsLiteral) m_Fields.Add((f, f.GetValue(null)));
                m_Scenes = (System.Collections.IDictionary)typeof(RenderSettings).GetField("s_SceneSettings", Statics).GetValue(null);
                foreach (System.Collections.DictionaryEntry e in m_Scenes) m_SceneEntries.Add((e.Key, e.Value));
            }

            /// <summary>A loaded scene: its RenderSettings document, then its lighting data, read as
            /// the loader does (same resolver, settings first).</summary>
            internal SceneData Scene(string renderSettings, ObjectRef lightingData, SphericalHarmonicsL2? probe)
            {
                var scene = new SceneData { IsLoaded = true, LoadingState = UnityEngine.SceneManagement.Scene.LoadingState.Loaded };
                var resolver = new LoadedFile();
                resolver.Objects[1001] = Sky;
                m_Resolvers[scene] = resolver;
                RenderSettings.SceneLoaded(scene, UnityEngine.Tests.TestYaml.DocumentBody(renderSettings), resolver);
                RenderSettings.SetBakedEnvironment(resolver, !lightingData.IsNull ? probe : null, null);
                return scene;
            }

            internal LoadedFile ResolverOf(SceneData scene) => m_Resolvers[scene];

            internal void Activate(SceneData scene) => RenderSettings.ActiveSceneChanged(scene);

            public void Dispose()
            {
                foreach (var (field, value) in m_Fields) field.SetValue(null, value);
                m_Scenes.Clear();
                foreach (var (key, value) in m_SceneEntries) m_Scenes[key] = value;
                Shader.SetGlobalTexture("_HaloFalloff", m_Halo);
                if (Sky != null && !Sky.m_Destroyed) UnityEngine.Object.DestroyImmediate(Sky);
            }
        }
    }
}

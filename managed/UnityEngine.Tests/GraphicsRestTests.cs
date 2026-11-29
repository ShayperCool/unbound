using System;
using System.Linq;
using System.Reflection;
using UnityEditor;
using UnityEditor.Rendering;
using UnityEngine;
using UnityEngine.Assertions;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    public sealed class GraphicsRestTests
    {
        [Fact]
        public void PassIdentifierStoresIndicesAndComparesByValue()
        {
            var a = new PassIdentifier(2, 5);
            var b = new PassIdentifier(2, 5);
            var c = new PassIdentifier(2, 6);
            var d = new PassIdentifier(1, 5);
            var def = default(PassIdentifier);

            Xunit.Assert.Equal(2u, a.SubshaderIndex);
            Xunit.Assert.Equal(5u, a.PassIndex);
            Xunit.Assert.Equal(0u, def.SubshaderIndex);
            Xunit.Assert.Equal(0u, def.PassIndex);
            Xunit.Assert.True(a.Equals(b));
            Xunit.Assert.True(a.Equals((object)b));
            Xunit.Assert.True(a == b);
            Xunit.Assert.False(a != b);
            Xunit.Assert.Equal(a.GetHashCode(), b.GetHashCode());
            Xunit.Assert.False(a.Equals(c));
            Xunit.Assert.True(a != c);
            Xunit.Assert.False(a == d);
            Xunit.Assert.False(a.Equals("not a PassIdentifier"));
        }

        [Fact]
        public void ShaderUtilNullAndInvalidInputsMatchEditorContracts()
        {
            Xunit.Assert.Throws<AssertionException>(() => ShaderUtil.GetShaderData(null));
            Xunit.Assert.Throws<ArgumentNullException>(() => ShaderUtil.GetShaderInfo(null));

            var pid = new PassIdentifier(0, 0);
            Xunit.Assert.False(ShaderUtil.PassHasKeyword(null, pid, default(LocalKeyword)));
            Xunit.Assert.False(ShaderUtil.PassHasKeyword(null, pid, default(LocalKeyword), ShaderType.Vertex));
            Xunit.Assert.False(ShaderUtil.PassHasKeyword(null, pid, default(LocalKeyword), ShaderType.Fragment, ShaderCompilerPlatform.Vulkan));
            Xunit.Assert.Empty(ShaderUtil.GetPassKeywords(null, pid));
            Xunit.Assert.Empty(ShaderUtil.GetPassKeywords(null, pid, ShaderType.Vertex));
            Xunit.Assert.Empty(ShaderUtil.GetPassKeywords(null, pid, ShaderType.Fragment, ShaderCompilerPlatform.Vulkan));
        }

        [Fact]
        public void ShaderDataAndShaderInfoExposeBuiltInShaderMetadata()
        {
            var shader = Shader.Find("Hidden/InternalErrorShader");
            Xunit.Assert.NotNull(shader);

            var info = ShaderUtil.GetShaderInfo(shader);
            Xunit.Assert.Equal("Hidden/InternalErrorShader", info.name);
            Xunit.Assert.True(info.supported);
            Xunit.Assert.False(info.hasErrors);
            Xunit.Assert.False(info.hasWarnings);

            var all = ShaderUtil.GetAllShaderInfo();
            Xunit.Assert.NotNull(all);
            Xunit.Assert.Contains(all, s => s.name == "Hidden/InternalErrorShader" && s.supported);

            var data = ShaderUtil.GetShaderData(shader);
            Xunit.Assert.NotNull(data);
            Xunit.Assert.Same(shader, data.SourceShader);
            Xunit.Assert.True(data.SubshaderCount >= 1);
            Xunit.Assert.True(data.SerializedSubshaderCount >= 1);
            Xunit.Assert.Equal(0, data.ActiveSubshaderIndex);
            Xunit.Assert.NotNull(data.ActiveSubshader);
            Xunit.Assert.Null(data.GetSubshader(-1));
            Xunit.Assert.Null(data.GetSubshader(data.SubshaderCount));
            Xunit.Assert.Null(data.GetSerializedSubshader(-1));
            Xunit.Assert.Null(data.GetSerializedSubshader(data.SerializedSubshaderCount));

            var sub = data.GetSubshader(0);
            Xunit.Assert.NotNull(sub);
            Xunit.Assert.True(sub.PassCount >= 1);
            Xunit.Assert.Null(sub.GetPass(-1));
            Xunit.Assert.Null(sub.GetPass(sub.PassCount));

            var pass = sub.GetPass(0);
            Xunit.Assert.NotNull(pass);
            Xunit.Assert.False(pass.IsGrabPass);
            Xunit.Assert.False(ShaderUtil.PassHasKeyword(shader, new PassIdentifier(0, 99), default(LocalKeyword)));
            Xunit.Assert.Empty(ShaderUtil.GetPassKeywords(shader, new PassIdentifier(99, 0)));
        }

        [Fact]
        public void LightmapEditorSettingsDelegatesToLightingSettingsAndPreservesEditorSemantics()
        {
#pragma warning disable 0618
            var prevScene = UnityEngine.SceneManagement.SceneManager.GetActiveScene();
            var testScene = UnityEngine.SceneManagement.SceneManager.CreateScene("GraphicsRestTestScene");
            UnityEngine.SceneManagement.SceneManager.SetActiveScene(testScene);
            var prevSettings = Lightmapping.TryGetLightingSettings(out var existing) ? existing : null;
            var prevReflComp = LightmapEditorSettings.reflectionCubemapCompression;
            try
            {
                Lightmapping.lightingSettings = null;
                Xunit.Assert.False(Lightmapping.TryGetLightingSettings(out _));

                // Reading defaults does not auto-create LightingSettings.
                Xunit.Assert.Equal(LightmapEditorSettings.Sampling.Fixed, LightmapEditorSettings.sampling);
                Xunit.Assert.Equal(2, LightmapEditorSettings.bounces);
                Xunit.Assert.Equal(2f, LightmapEditorSettings.filteringAtrousPositionSigmaIndirect);
                Xunit.Assert.Equal(2f, LightmapEditorSettings.filteringAtrousPositionSigmaAO);
                Xunit.Assert.False(Lightmapping.TryGetLightingSettings(out _));

                // Writing auto-creates LightingSettings and delegates.
                LightmapEditorSettings.bounces = 4;
                Xunit.Assert.True(Lightmapping.TryGetLightingSettings(out var created));
                Xunit.Assert.NotNull(created);
                Xunit.Assert.Equal(4, LightmapEditorSettings.bounces);
                Xunit.Assert.Equal(4, created.maxBounces);

                // Unity 6000.0 reports Sampling.Fixed even after setting Sampling.Auto.
                LightmapEditorSettings.sampling = LightmapEditorSettings.Sampling.Auto;
                Xunit.Assert.Equal(LightmapEditorSettings.Sampling.Fixed, LightmapEditorSettings.sampling);

                // filteringAtrousPositionSigmaAO aliases filteringAtrousPositionSigmaIndirect (UnityCsReference + graphicsrest).
                LightmapEditorSettings.filteringAtrousPositionSigmaIndirect = 1.25f;
                Xunit.Assert.Equal(1.25f, LightmapEditorSettings.filteringAtrousPositionSigmaAO);
                LightmapEditorSettings.filteringAtrousPositionSigmaAO = 0.75f;
                Xunit.Assert.Equal(0.75f, LightmapEditorSettings.filteringAtrousPositionSigmaIndirect);
                Xunit.Assert.Equal(0.75f, LightmapEditorSettings.filteringAtrousPositionSigmaAO);

                // Reflection cubemap compression round-trips.
                LightmapEditorSettings.reflectionCubemapCompression = ReflectionCubemapCompression.Uncompressed;
                Xunit.Assert.Equal(ReflectionCubemapCompression.Uncompressed, LightmapEditorSettings.reflectionCubemapCompression);

                // Internal members match Editor contracts.
                var lmType = typeof(LightmapEditorSettings);
                var getLm = lmType.GetMethod("GetLightmapSettings", BindingFlags.Static | BindingFlags.NonPublic);
                Xunit.Assert.NotNull(getLm);
                var lmObj = getLm.Invoke(null, null) as UnityEngine.Object;
                Xunit.Assert.NotNull(lmObj);
                Xunit.Assert.IsType<LightmapSettings>(lmObj);

                var envMis = lmType.GetProperty("environmentMIS", BindingFlags.Static | BindingFlags.NonPublic);
                Xunit.Assert.NotNull(envMis);
                Xunit.Assert.Equal(1, (int)envMis.GetValue(null));
                envMis.SetValue(null, 0);
                Xunit.Assert.Equal(0, (int)envMis.GetValue(null));
                Xunit.Assert.False(created.environmentImportanceSampling);

                // Deprecated properties read default values without throwing.
                Xunit.Assert.Equal(0f, LightmapEditorSettings.aoContrast);
                Xunit.Assert.Equal(0f, LightmapEditorSettings.aoAmount);
                Xunit.Assert.False(LightmapEditorSettings.lockAtlas);
            }
            finally
            {
                LightmapEditorSettings.reflectionCubemapCompression = prevReflComp;
                Lightmapping.lightingSettings = prevSettings;
                if (prevScene.IsValid()) UnityEngine.SceneManagement.SceneManager.SetActiveScene(prevScene);
                UnityEngine.SceneManagement.SceneManager.UnloadSceneAsync(testScene);
            }
#pragma warning restore 0618
        }
    }
}

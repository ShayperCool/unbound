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
            Xunit.Assert.Equal(1u.GetHashCode() ^ 2u.GetHashCode(), new PassIdentifier(1, 2).GetHashCode());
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
            // Measured on Unity 6000.0.71f1 (tests/projects/shaderrenderqueue errorShader.shaderInfo.supported
            // and errorShader.allShaderInfo.supported): Hidden/InternalErrorShader reports
            // isSupported / GetShaderInfo.supported == false, while GetAllShaderInfo lists it
            // with supported == true. Unmeasured release families keep true.
            Xunit.Assert.Equal(!Unbound.Runtime.Compat.ShaderSubShaderSelectionMeasured, info.supported);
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
        public void ParsedDeclarationsExerciseSerializedSubshadersGrabPassTagsAndStageKeywords()
        {
            var prevCall = Unbound.Runtime.ShaderDeclarations.s_CallForTests;
            const string shaderName = "Tests/GraphicsRestParsedDecl";
            try
            {
                const string declJson = """
                {
                  "found": true,
                  "builtin": false,
                  "serialized_subshader_count": 2,
                  "subshaders_known": true,
                  "keywords_known": true,
                  "transient": false,
                  "reason": "",
                  "subshaders": [
                    {
                      "tags": [["Custom", "GL"]],
                      "lod": 200,
                      "runs": true,
                      "passes": [
                        {
                          "name": "MAIN",
                          "tags": [["LightMode", "ForwardBase"], ["PassTag", "P0"]],
                          "keyword_sets": [["_", "KW_LIVE"]],
                          "keyword_sets_reason": "",
                          "keyword_sets_transient": false,
                          "procedural_instancing": false,
                          "instancing": false,
                          "is_grab_pass": false,
                          "source_code": "// gl pass",
                          "stages": 3,
                          "stage_keywords": [["KW_LIVE", 127], ["KW_FRAG", 2], ["KW_ABSENT_GEOM", 4]]
                        },
                        {
                          "name": "",
                          "tags": [["LightMode", "GrabPass"], ["CustomGrab", "KeepMe"]],
                          "keyword_sets": null,
                          "keyword_sets_reason": "grab",
                          "keyword_sets_transient": false,
                          "procedural_instancing": null,
                          "instancing": null,
                          "is_grab_pass": true,
                          "source_code": null,
                          "stages": 0,
                          "stage_keywords": []
                        }
                      ]
                    }
                  ],
                  "serialized_subshaders": [
                    {
                      "tags": [["Custom", "D3D"]],
                      "lod": 300,
                      "runs": false,
                      "passes": [
                        {
                          "name": "D3D_PASS",
                          "tags": [],
                          "keyword_sets": [],
                          "keyword_sets_reason": "",
                          "keyword_sets_transient": false,
                          "procedural_instancing": false,
                          "instancing": false,
                          "is_grab_pass": false,
                          "source_code": "// d3d",
                          "stages": 3,
                          "stage_keywords": []
                        }
                      ]
                    },
                    {
                      "tags": [["Custom", "GL"]],
                      "lod": 200,
                      "runs": true,
                      "passes": [
                        {
                          "name": "MAIN",
                          "tags": [["LightMode", "ForwardBase"], ["PassTag", "P0"]],
                          "keyword_sets": [["_", "KW_LIVE"]],
                          "keyword_sets_reason": "",
                          "keyword_sets_transient": false,
                          "procedural_instancing": false,
                          "instancing": false,
                          "is_grab_pass": false,
                          "source_code": "// gl pass",
                          "stages": 3,
                          "stage_keywords": [["KW_LIVE", 127], ["KW_FRAG", 2], ["KW_ABSENT_GEOM", 4]]
                        }
                      ]
                    }
                  ],
                  "keywords": [
                    {"name": "STEREO_INSTANCING_ON", "local": false, "dynamic": false},
                    {"name": "UNITY_SINGLE_PASS_STEREO", "local": false, "dynamic": false},
                    {"name": "STEREO_MULTIVIEW_ON", "local": false, "dynamic": false},
                    {"name": "STEREO_CUBEMAP_RENDER_ON", "local": false, "dynamic": false},
                    {"name": "KW_LIVE", "local": false, "dynamic": false},
                    {"name": "KW_FRAG", "local": false, "dynamic": false},
                    {"name": "KW_ABSENT_GEOM", "local": false, "dynamic": false}
                  ]
                }
                """;

                Unbound.Runtime.ShaderDeclarations.s_CallForTests = (op, arg) =>
                {
                    if (op == "shader-list") return "[\"Tests/GraphicsRestParsedDecl\"]";
                    if (op == "shader-declarations" && arg.Contains(shaderName, StringComparison.Ordinal)) return declJson;
                    return "{\"found\":false}";
                };
                Unbound.Runtime.ShaderDeclarations.ResetForTests();

                var shader = ShaderUtil.CreateShaderAsset($"Shader \"{shaderName}\" {{ SubShader {{ Pass {{}} }} }}");
                var all = ShaderUtil.GetAllShaderInfo();
                Xunit.Assert.Contains(all, s => s.name == shaderName);

                var sd = ShaderUtil.GetShaderData(shader);
                Xunit.Assert.Equal(1, sd.SubshaderCount);
                Xunit.Assert.Equal(2, sd.SerializedSubshaderCount);
                Xunit.Assert.Equal("GL", sd.GetSubshader(0).FindTagValue(new ShaderTagId("Custom")).name);
                Xunit.Assert.Equal("D3D", sd.GetSerializedSubshader(0).FindTagValue(new ShaderTagId("Custom")).name);
                Xunit.Assert.Equal("GL", sd.GetSerializedSubshader(1).FindTagValue(new ShaderTagId("Custom")).name);

                var p0 = sd.GetSubshader(0).GetPass(0);
                Xunit.Assert.Equal("MAIN", p0.Name);
                Xunit.Assert.Equal("// gl pass", p0.SourceCode);
                Xunit.Assert.True(p0.HasShaderStage(ShaderType.Vertex));
                Xunit.Assert.True(p0.HasShaderStage(ShaderType.Fragment));
                Xunit.Assert.False(p0.HasShaderStage(ShaderType.Geometry));

                var grab = sd.GetSubshader(0).GetPass(1);
                Xunit.Assert.True(grab.IsGrabPass);
                Xunit.Assert.Equal(ShaderTagId.none, grab.FindTagValue(new ShaderTagId("LightMode")));
                Xunit.Assert.Equal("KeepMe", grab.FindTagValue(new ShaderTagId("CustomGrab")).name);

                // PassIdentifier indexes serialized subshaders: (0,0) is D3D (only stereo), (1,0) is GL (has KW_LIVE & KW_FRAG, excludes absent-stage KW_ABSENT_GEOM).
                var kwLive = new LocalKeyword(shader, "KW_LIVE");
                var kwFrag = new LocalKeyword(shader, "KW_FRAG");
                var kwGeom = new LocalKeyword(shader, "KW_ABSENT_GEOM");
                var pidD3d = new PassIdentifier(0, 0);
                var pidGl = new PassIdentifier(1, 0);

                Xunit.Assert.False(ShaderUtil.PassHasKeyword(shader, pidD3d, kwLive));
                Xunit.Assert.True(ShaderUtil.PassHasKeyword(shader, pidGl, kwLive));
                Xunit.Assert.False(ShaderUtil.PassHasKeyword(shader, pidGl, kwGeom));
                Xunit.Assert.False(ShaderUtil.PassHasKeyword(shader, pidGl, kwFrag, ShaderType.Vertex));
                Xunit.Assert.True(ShaderUtil.PassHasKeyword(shader, pidGl, kwFrag, ShaderType.Fragment));

                var glKws = ShaderUtil.GetPassKeywords(shader, pidGl).Select(k => k.name).ToHashSet();
                Xunit.Assert.Contains("KW_LIVE", glKws);
                Xunit.Assert.Contains("KW_FRAG", glKws);
                Xunit.Assert.DoesNotContain("KW_ABSENT_GEOM", glKws);
                Xunit.Assert.Contains("STEREO_INSTANCING_ON", glKws);

                // Fallback SubShader index (2,0) beyond SerializedSubShaders is NOT indexed by PassHasKeyword/GetPassKeywords.
                var pidFallback = new PassIdentifier(2, 0);
                Xunit.Assert.False(ShaderUtil.PassHasKeyword(shader, pidFallback, kwLive));
                Xunit.Assert.Empty(ShaderUtil.GetPassKeywords(shader, pidFallback));

                // Out-of-range GetSubshaderLOD on a known shader returns 0 quietly without Stubs.Ignored.
                var prevLog = Debug.unityLogger.logHandler;
                var capturedLogs = new System.Collections.Generic.List<string>();
                Debug.unityLogger.logHandler = new CapturingLogHandler(capturedLogs);
                try
                {
                    Unbound.Runtime.Stubs.Forget("ShaderUtil.GetSubshaderLOD");
                    Xunit.Assert.Equal(0, sd.GetSerializedSubshader(1).LevelOfDetail);
                    Xunit.Assert.DoesNotContain(capturedLogs, m => m.Contains("ShaderUtil.GetSubshaderLOD", StringComparison.Ordinal));

                    // serialized_subshaders_known: false must NOT silently fall back to copying SubShaders,
                    // and must emit loud Stubs.Ignored diagnostics when queried.
                    const string unknownSerName = "Tests/GraphicsRestUnknownSer";
                    const string unknownSerJson = """
                    {
                      "found": true,
                      "builtin": false,
                      "serialized_subshader_count": 2,
                      "serialized_subshaders_known": false,
                      "serialized_subshaders": null,
                      "subshaders_known": true,
                      "keywords_known": true,
                      "transient": false,
                      "reason": "",
                      "subshaders": [
                        {"tags": [["Custom", "GL"]], "lod": 200, "runs": true, "passes": [{"name": "P0", "tags": [], "is_grab_pass": false, "stages": 3, "stage_keywords": [["KW_LIVE", 127]]}]}
                      ],
                      "keywords": [
                        {"name": "STEREO_INSTANCING_ON", "local": false, "dynamic": false},
                        {"name": "UNITY_SINGLE_PASS_STEREO", "local": false, "dynamic": false},
                        {"name": "STEREO_MULTIVIEW_ON", "local": false, "dynamic": false},
                        {"name": "STEREO_CUBEMAP_RENDER_ON", "local": false, "dynamic": false},
                        {"name": "KW_LIVE", "local": false, "dynamic": false}
                      ]
                    }
                    """;
                    Unbound.Runtime.ShaderDeclarations.s_CallForTests = (op, arg) =>
                    {
                        if (op == "shader-declarations" && arg.Contains(unknownSerName, StringComparison.Ordinal)) return unknownSerJson;
                        return "{\"found\":false}";
                    };
                    var unknownSerShader = ShaderUtil.CreateShaderAsset($"Shader \"{unknownSerName}\" {{ SubShader {{ Pass {{}} }} }}");
                    var unknownSd = ShaderUtil.GetShaderData(unknownSerShader);
                    capturedLogs.Clear();
                    Unbound.Runtime.Stubs.Forget("ShaderUtil.FindSerializedSubShaderTagValue");
                    Unbound.Runtime.Stubs.Forget("ShaderUtil.GetPassKeywords");
                    Xunit.Assert.Equal(ShaderTagId.none, unknownSd.GetSerializedSubshader(0).FindTagValue(new ShaderTagId("Custom")));
                    Xunit.Assert.Empty(ShaderUtil.GetPassKeywords(unknownSerShader, new PassIdentifier(0, 0)));
                    Xunit.Assert.Contains(capturedLogs, m => m.Contains("ShaderUtil.FindSerializedSubShaderTagValue", StringComparison.Ordinal));
                    Xunit.Assert.Contains(capturedLogs, m => m.Contains("ShaderUtil.GetPassKeywords", StringComparison.Ordinal));

                    // Unnamed shader (ShaderDeclarations.Of returns s_None silently with Reason="not asked")
                    // must still emit loud Stubs.Ignored diagnostics across ShaderUtil query APIs.
                    var unnamedShader = ShaderUtil.CreateShaderAsset("SubShader { Pass { } }");
                    var unnamedSd = ShaderUtil.GetShaderData(unnamedShader);
                    capturedLogs.Clear();
                    Unbound.Runtime.Stubs.Forget("ShaderUtil.GetShaderActiveSubshaderIndex");
                    Unbound.Runtime.Stubs.Forget("ShaderUtil.FindSerializedSubShaderTagValue");
                    Unbound.Runtime.Stubs.Forget("ShaderUtil.GetPassKeywords");
                    Unbound.Runtime.Stubs.Forget("ShaderUtil.IsGrabPass");
                    Unbound.Runtime.Stubs.Forget("ShaderUtil.GetShaderPassName");
                    Unbound.Runtime.Stubs.Forget("ShaderUtil.GetShaderPassSourceCode");
                    Unbound.Runtime.Stubs.Forget("ShaderUtil.FindPassTagValue");
                    Unbound.Runtime.Stubs.Forget("ShaderUtil.PassHasShaderStage");
                    Unbound.Runtime.Stubs.Forget("ShaderUtil.GetShaderTotalPassCount");
                    _ = unnamedSd.ActiveSubshaderIndex;
                    _ = unnamedSd.GetSerializedSubshader(0).FindTagValue(new ShaderTagId("Custom"));
                    _ = ShaderUtil.GetPassKeywords(unnamedShader, new PassIdentifier(0, 0));
                    _ = unnamedSd.GetSubshader(0).GetPass(0).IsGrabPass;
                    _ = unnamedSd.GetSubshader(0).GetPass(0).Name;
                    _ = unnamedSd.GetSubshader(0).GetPass(0).SourceCode;
                    _ = unnamedSd.GetSubshader(0).GetPass(0).FindTagValue(new ShaderTagId("LightMode"));
                    _ = unnamedSd.GetSubshader(0).GetPass(0).HasShaderStage(ShaderType.Vertex);
                    _ = unnamedSd.GetSubshader(0).PassCount;
                    Xunit.Assert.Contains(capturedLogs, m => m.Contains("ShaderUtil.GetShaderActiveSubshaderIndex", StringComparison.Ordinal));
                    Xunit.Assert.Contains(capturedLogs, m => m.Contains("ShaderUtil.FindSerializedSubShaderTagValue", StringComparison.Ordinal));
                    Xunit.Assert.Contains(capturedLogs, m => m.Contains("ShaderUtil.GetPassKeywords", StringComparison.Ordinal));
                    Xunit.Assert.Contains(capturedLogs, m => m.Contains("ShaderUtil.IsGrabPass", StringComparison.Ordinal));
                    Xunit.Assert.Contains(capturedLogs, m => m.Contains("ShaderUtil.GetShaderPassName", StringComparison.Ordinal));
                    Xunit.Assert.Contains(capturedLogs, m => m.Contains("ShaderUtil.GetShaderPassSourceCode", StringComparison.Ordinal));
                    Xunit.Assert.Contains(capturedLogs, m => m.Contains("ShaderUtil.FindPassTagValue", StringComparison.Ordinal));
                    Xunit.Assert.Contains(capturedLogs, m => m.Contains("ShaderUtil.PassHasShaderStage", StringComparison.Ordinal));
                    Xunit.Assert.Contains(capturedLogs, m => m.Contains("ShaderUtil.GetShaderTotalPassCount", StringComparison.Ordinal));
                }
                finally
                {
                    Debug.unityLogger.logHandler = prevLog;
                }
            }
            finally
            {
                Unbound.Runtime.ShaderDeclarations.s_CallForTests = prevCall;
                Unbound.Runtime.ShaderDeclarations.ResetForTests();
            }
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

                // Unity 6000.0 reports Sampling.Fixed even after setting Sampling.Auto; unmeasured families keep assigned value.
                LightmapEditorSettings.sampling = LightmapEditorSettings.Sampling.Auto;
                if (Unbound.Runtime.Compat.BakeFilesMeasured)
                    Xunit.Assert.Equal(LightmapEditorSettings.Sampling.Fixed, LightmapEditorSettings.sampling);
                else
                    Xunit.Assert.Equal(LightmapEditorSettings.Sampling.Auto, LightmapEditorSettings.sampling);

                // maxAtlasHeight is independent of maxAtlasSize (Unity 6000.0 LightmapEditorSettingsDeprecated.cs).
                int origMaxSize = LightmapEditorSettings.maxAtlasSize;
                int origMaxHeight = LightmapEditorSettings.maxAtlasHeight;
                try
                {
                    LightmapEditorSettings.maxAtlasSize = 512;
                    Xunit.Assert.Equal(origMaxHeight, LightmapEditorSettings.maxAtlasHeight);
                    LightmapEditorSettings.maxAtlasHeight = 2048;
                    Xunit.Assert.Equal(2048, LightmapEditorSettings.maxAtlasHeight);
                    Xunit.Assert.Equal(512, LightmapEditorSettings.maxAtlasSize);
                }
                finally
                {
                    LightmapEditorSettings.maxAtlasSize = origMaxSize;
                    LightmapEditorSettings.maxAtlasHeight = origMaxHeight;
                }

                // filteringAtrousPositionSigmaAO aliases filteringAtrousPositionSigmaIndirect (UnityCsReference + graphicsrest).
                LightmapEditorSettings.filteringAtrousPositionSigmaIndirect = 1.25f;
                Xunit.Assert.Equal(1.25f, LightmapEditorSettings.filteringAtrousPositionSigmaAO);
                LightmapEditorSettings.filteringAtrousPositionSigmaAO = 0.75f;
                Xunit.Assert.Equal(0.75f, LightmapEditorSettings.filteringAtrousPositionSigmaIndirect);
                Xunit.Assert.Equal(0.75f, LightmapEditorSettings.filteringAtrousPositionSigmaAO);

                // Reflection cubemap compression is per-scene (does not leak across active scenes) and loads from ClassId 157 YAML.
                LightmapEditorSettings.reflectionCubemapCompression = ReflectionCubemapCompression.Uncompressed;
                Xunit.Assert.Equal(ReflectionCubemapCompression.Uncompressed, LightmapEditorSettings.reflectionCubemapCompression);
                var otherScene = UnityEngine.SceneManagement.SceneManager.CreateScene("GraphicsRestOtherScene");
                try
                {
                    UnityEngine.SceneManagement.SceneManager.SetActiveScene(otherScene);
                    Xunit.Assert.Equal(ReflectionCubemapCompression.Auto, LightmapEditorSettings.reflectionCubemapCompression);
                    // Feed a ClassId 157 YAML document with non-default m_ReflectionCompression: 0 (Uncompressed) through SceneSettings.Apply.
                    var doc157 = Unbound.Tests.UnityYaml.Parse("--- !u!157 &157\nLightmapSettings:\n  m_LightmapEditorSettings:\n    m_ReflectionCompression: 0\n")[0];
                    Unbound.Runtime.SceneSettings.Apply(doc157, null, Unbound.Runtime.SceneRegistry.Active);
                    Xunit.Assert.Equal(ReflectionCubemapCompression.Uncompressed, LightmapEditorSettings.reflectionCubemapCompression);
                }
                finally
                {
                    UnityEngine.SceneManagement.SceneManager.SetActiveScene(testScene);
                    UnityEngine.SceneManagement.SceneManager.UnloadSceneAsync(otherScene);
                }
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

        [Fact]
        public void GetAllShaderInfoSkipsSyntheticEngineVariantShaders()
        {
            var baseShader = ShaderUtil.CreateShaderAsset("Shader \"Tests/SyntheticVariantBase\" { SubShader { Pass { } } }");
            var variant = Shader.VertexLit(baseShader);
            try
            {
                Xunit.Assert.True(variant.m_Variant);
                var all = ShaderUtil.GetAllShaderInfo();
                Xunit.Assert.Contains(all, s => s.name == "Tests/SyntheticVariantBase");
                Xunit.Assert.DoesNotContain(all, s => s.name == variant.name);
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(variant);
                UnityEngine.Object.DestroyImmediate(baseShader);
            }
        }

        [Fact]
        public void MixedSubShaderSeparatesRuntimeAndSerializedPassesWithoutStubNotice()
        {
            var prevCall = Unbound.Runtime.ShaderDeclarations.s_CallForTests;
            var prevPassCall = Unbound.Runtime.ShaderPassInfo.s_CallForTests;
            var prevLog = Debug.unityLogger.logHandler;
            var capturedLogs = new System.Collections.Generic.List<string>();
            Unbound.Runtime.ShaderDeclarations.ResetForTests();
            Unbound.Runtime.ShaderPassInfo.ResetForTests();
            const string shaderName = "Tests/GraphicsRestMixedManaged";
            const string json = """
            {
              "found": true,
              "builtin": false,
              "serialized_subshader_count": 1,
              "serialized_subshaders_known": true,
              "serialized_subshaders": [
                {
                  "tags": [["QUEUE", "Geometry+5"], ["Custom", "MixedSub"]],
                  "lod": 100,
                  "runs": true,
                  "passes": [
                    {"name": "P0_D3D", "tags": [["LIGHTMODE", "LM0"], ["PassTag", "T0"]], "is_grab_pass": false, "stages": 3, "stage_keywords": [["KW_MIX_D3D", 127]]},
                    {"name": "P1_GL", "tags": [["LIGHTMODE", "LM1"], ["PassTag", "T1"]], "is_grab_pass": false, "stages": 3, "stage_keywords": [["KW_MIX_GL1", 127]]},
                    {"name": "P2_EXCL", "tags": [["LIGHTMODE", "LM2"], ["PassTag", "T2"]], "is_grab_pass": false, "stages": 3, "stage_keywords": [["KW_MIX_EXCL", 127]]},
                    {"name": "P3_GL", "tags": [["LIGHTMODE", "LM3"], ["PassTag", "T3"]], "is_grab_pass": false, "stages": 3, "stage_keywords": [["KW_MIX_GL2", 127]]}
                  ]
                }
              ],
              "subshaders_known": true,
              "keywords_known": true,
              "transient": false,
              "reason": "",
              "subshaders": [
                {
                  "tags": [["QUEUE", "Geometry+5"], ["Custom", "MixedSub"]],
                  "lod": 100,
                  "runs": true,
                  "passes": [
                    {"name": "P1_GL", "tags": [["LIGHTMODE", "LM1"], ["PassTag", "T1"]], "is_grab_pass": false, "stages": 3, "stage_keywords": [["KW_MIX_GL1", 127]]},
                    {"name": "P3_GL", "tags": [["LIGHTMODE", "LM3"], ["PassTag", "T3"]], "is_grab_pass": false, "stages": 3, "stage_keywords": [["KW_MIX_GL2", 127]]}
                  ]
                }
              ],
              "keywords": [
                {"name": "STEREO_INSTANCING_ON", "local": false, "dynamic": false},
                {"name": "UNITY_SINGLE_PASS_STEREO", "local": false, "dynamic": false},
                {"name": "STEREO_MULTIVIEW_ON", "local": false, "dynamic": false},
                {"name": "STEREO_CUBEMAP_RENDER_ON", "local": false, "dynamic": false},
                {"name": "KW_MIX_D3D", "local": false, "dynamic": false},
                {"name": "KW_MIX_GL1", "local": false, "dynamic": false},
                {"name": "KW_MIX_EXCL", "local": false, "dynamic": false},
                {"name": "KW_MIX_GL2", "local": false, "dynamic": false}
              ]
            }
            """;
            const string passInfoJson = """
            {
              "shader": "Tests/GraphicsRestMixedManaged",
              "found": true,
              "known": true,
              "tags": {"Queue": "Geometry+5", "Custom": "MixedSub"},
              "passes": [
                {"name": "P1_GL", "tags": {"LightMode": "LM1", "PassTag": "T1"}},
                {"name": "P3_GL", "tags": {"LightMode": "LM3", "PassTag": "T3"}}
              ]
            }
            """;
            Shader shader = null;
            Material mat = null;
            try
            {
                Debug.unityLogger.logHandler = new CapturingLogHandler(capturedLogs);
                Unbound.Runtime.ShaderDeclarations.s_CallForTests = (op, arg) =>
                {
                    if (op == "shader-declarations" && arg.Contains(shaderName, StringComparison.Ordinal)) return json;
                    return "{\"found\":false}";
                };
                Unbound.Runtime.ShaderPassInfo.s_CallForTests = name =>
                    name == shaderName ? passInfoJson : "{\"shader\":\"\",\"found\":false,\"tags\":{},\"passes\":[]}";
                shader = ShaderUtil.CreateShaderAsset($"Shader \"{shaderName}\" {{ SubShader {{ Pass {{}} }} }}");
                mat = new Material(shader);

                Xunit.Assert.Equal(1, shader.subshaderCount);
                Xunit.Assert.Equal(2, shader.passCount);
                Xunit.Assert.Equal(2, shader.GetPassCountInSubshader(0));
                Xunit.Assert.Equal(2005, shader.renderQueue);
                Xunit.Assert.Equal(2, mat.passCount);
                Xunit.Assert.Equal(2005, mat.renderQueue);
                Xunit.Assert.Equal(-1, mat.FindPass("P0_D3D"));
                Xunit.Assert.Equal(0, mat.FindPass("P1_GL"));
                Xunit.Assert.Equal(-1, mat.FindPass("P2_EXCL"));
                Xunit.Assert.Equal(1, mat.FindPass("P3_GL"));
                Xunit.Assert.Equal("P1_GL", mat.GetPassName(0));
                Xunit.Assert.Equal("P3_GL", mat.GetPassName(1));
                Xunit.Assert.Equal("LM1", shader.FindPassTagValue(0, new ShaderTagId("LightMode")).name);
                Xunit.Assert.Equal("LM3", shader.FindPassTagValue(1, new ShaderTagId("LightMode")).name);

                // Also verify headless fallback (ShaderPassInfo unavailable) reads runtime kept passes
                // from ShaderDeclarations consistently under both built-in RP and an active SRP.
                Unbound.Runtime.ShaderPassInfo.s_CallForTests = null;
                Unbound.Runtime.ShaderPassInfo.ResetForTests();
                Xunit.Assert.Equal(-1, mat.FindPass("P0_D3D"));
                Xunit.Assert.Equal(0, mat.FindPass("P1_GL"));
                Xunit.Assert.Equal(-1, mat.FindPass("P2_EXCL"));
                Xunit.Assert.Equal(1, mat.FindPass("P3_GL"));
                Xunit.Assert.Equal("P1_GL", mat.GetPassName(0));
                Xunit.Assert.Equal("P3_GL", mat.GetPassName(1));
                Xunit.Assert.Equal("LM1", shader.FindPassTagValue(0, new ShaderTagId("LightMode")).name);
                Xunit.Assert.Equal("LM3", shader.FindPassTagValue(1, new ShaderTagId("LightMode")).name);

                string prevPipeline = Shader.globalRenderPipeline;
                try
                {
                    Shader.globalRenderPipeline = "UniversalPipeline";
                    Xunit.Assert.Equal(2, mat.passCount);
                    Xunit.Assert.Equal(-1, mat.FindPass("P0_D3D"));
                    Xunit.Assert.Equal(0, mat.FindPass("P1_GL"));
                    Xunit.Assert.Equal(1, mat.FindPass("P3_GL"));
                    Xunit.Assert.Equal("P1_GL", mat.GetPassName(0));
                    Xunit.Assert.Equal("P3_GL", mat.GetPassName(1));
                    Xunit.Assert.Equal("LM1", shader.FindPassTagValue(0, new ShaderTagId("LightMode")).name);
                    Xunit.Assert.Equal("LM3", shader.FindPassTagValue(1, new ShaderTagId("LightMode")).name);
                }
                finally
                {
                    Shader.globalRenderPipeline = prevPipeline;
                }

                // Also verify LOD-hidden FindPass/GetPassName path enters HiddenPassNames (IsLodHidden == true)
                // and reads runtime kept passes from ShaderDeclarations instead of the error-shader fallback.
                Unbound.Runtime.ShaderPassInfo.ResetForTests();
                Unbound.Runtime.ShaderPassInfo.s_CallForTests = name =>
                    name == shaderName ? passInfoJson : "{\"shader\":\"\",\"found\":false,\"tags\":{},\"passes\":[]}";
                shader.maximumLOD = 50;
                Xunit.Assert.True(shader.IsLodHidden);
                Xunit.Assert.Equal(-1, mat.FindPass("P0_D3D"));
                Xunit.Assert.Equal(0, mat.FindPass("P1_GL"));
                Xunit.Assert.Equal(1, mat.FindPass("P3_GL"));
                Xunit.Assert.Equal("P1_GL", mat.GetPassName(0));
                Xunit.Assert.Equal("P3_GL", mat.GetPassName(1));
                shader.maximumLOD = int.MaxValue;
                Unbound.Runtime.ShaderPassInfo.s_CallForTests = null;
                Unbound.Runtime.ShaderPassInfo.ResetForTests();

                var sd = ShaderUtil.GetShaderData(shader);
                Xunit.Assert.Equal(1, sd.SubshaderCount);
                Xunit.Assert.Equal(1, sd.SerializedSubshaderCount);
                Xunit.Assert.Equal(2, sd.GetSubshader(0).PassCount);
                Xunit.Assert.Equal(2, sd.GetSerializedSubshader(0).PassCount);
                Xunit.Assert.Equal("MixedSub", sd.GetSerializedSubshader(0).FindTagValue(new ShaderTagId("Custom")).name);
                Xunit.Assert.Equal("P1_GL", sd.GetSubshader(0).GetPass(0).Name);
                Xunit.Assert.Equal("P3_GL", sd.GetSubshader(0).GetPass(1).Name);

                var kwD3d = new LocalKeyword(shader, "KW_MIX_D3D");
                var kwGl1 = new LocalKeyword(shader, "KW_MIX_GL1");
                var kwExcl = new LocalKeyword(shader, "KW_MIX_EXCL");
                var kwGl2 = new LocalKeyword(shader, "KW_MIX_GL2");
                Xunit.Assert.True(ShaderUtil.PassHasKeyword(shader, new PassIdentifier(0, 0), kwD3d));
                Xunit.Assert.False(ShaderUtil.PassHasKeyword(shader, new PassIdentifier(0, 0), kwGl1));
                Xunit.Assert.True(ShaderUtil.PassHasKeyword(shader, new PassIdentifier(0, 1), kwGl1));
                Xunit.Assert.True(ShaderUtil.PassHasKeyword(shader, new PassIdentifier(0, 2), kwExcl));
                Xunit.Assert.True(ShaderUtil.PassHasKeyword(shader, new PassIdentifier(0, 3), kwGl2));
                Xunit.Assert.Empty(ShaderUtil.GetPassKeywords(shader, new PassIdentifier(0, 4)));

                Xunit.Assert.DoesNotContain(capturedLogs, m => m.Contains("ShaderDeclarations", StringComparison.Ordinal));
            }
            finally
            {
                Debug.unityLogger.logHandler = prevLog;
                if (mat != null) UnityEngine.Object.DestroyImmediate(mat);
                if (shader != null) UnityEngine.Object.DestroyImmediate(shader);
                Unbound.Runtime.ShaderDeclarations.s_CallForTests = prevCall;
                Unbound.Runtime.ShaderPassInfo.s_CallForTests = prevPassCall;
                Unbound.Runtime.ShaderDeclarations.ResetForTests();
                Unbound.Runtime.ShaderPassInfo.ResetForTests();
            }
        }

        sealed class CapturingLogHandler : ILogHandler
        {
            readonly System.Collections.Generic.List<string> m_Messages;
            internal CapturingLogHandler(System.Collections.Generic.List<string> messages) => m_Messages = messages;
            public void LogFormat(LogType logType, UnityEngine.Object context, string format, params object[] args)
                => m_Messages.Add(args != null && args.Length > 0 ? string.Format(format, args) : format);
            public void LogException(Exception exception, UnityEngine.Object context)
                => m_Messages.Add(exception?.ToString() ?? string.Empty);
        }
    }
}

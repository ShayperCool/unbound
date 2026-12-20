using System;
using System.Collections.Generic;
using System.Text.Json;
using Unbound.Runtime;
using UnityEditor;
using UnityEngine.Rendering;
using Xunit;

namespace UnityEngine.Tests
{
    /// <summary>
    /// Instanced terrain rendering (<see cref="Terrain.drawInstanced"/>): heightmap/normalmap
    /// binding, per-patch <c>_TerrainPatchInstanceData</c> with <see cref="DrawSetup"/> mesh
    /// instancing, runtime toggle and <see cref="TerrainData.SetHeights"/> refresh, fallback when
    /// the shader lacks an <c>INSTANCING_ON</c> variant or under unmeasured release families, and
    /// cached per-object light application across instanced patches.
    /// </summary>
    public class TerrainInstancedTests : IDisposable
    {
        readonly Dictionary<string, string> m_Shaders = new Dictionary<string, string>();
        readonly Dictionary<string, string> m_PassInfos = new Dictionary<string, string>();
        readonly List<Object> m_Objects = new List<Object>();
        readonly Func<string, string, string> m_PrevCall;
        readonly int? m_PrevFrame;
        readonly Func<string, string> m_PrevPassCall;
        readonly string m_PrevPipeline;

        public TerrainInstancedTests()
        {
            m_PrevCall = ShaderDeclarations.s_CallForTests;
            m_PrevFrame = ShaderDeclarations.s_FrameForTests;
            m_PrevPassCall = ShaderPassInfo.s_CallForTests;
            m_PrevPipeline = Shader.globalRenderPipeline;
            ShaderDeclarations.ResetForTests();
            ShaderPassInfo.ResetForTests();
            ShaderDeclarations.s_FrameForTests = 1;
            ShaderDeclarations.s_CallForTests = Call;
            ShaderPassInfo.s_CallForTests = CallPassInfo;
        }

        public void Dispose()
        {
            foreach (var o in m_Objects)
                if (o != null) Object.DestroyImmediate(o);
            Shader.globalRenderPipeline = m_PrevPipeline;
            ShaderDeclarations.s_CallForTests = m_PrevCall;
            ShaderDeclarations.s_FrameForTests = m_PrevFrame;
            ShaderDeclarations.ResetForTests();
            ShaderPassInfo.ResetForTests();
            ShaderPassInfo.s_CallForTests = m_PrevPassCall;
        }

        string Call(string method, string request)
        {
            using var document = JsonDocument.Parse(request);
            return method == "shader-declarations" && m_Shaders.TryGetValue(document.RootElement.GetProperty("name").GetString(), out var s)
                ? s
                : "{\"found\":false,\"subshaders_known\":false,\"keywords_known\":false,\"transient\":false,\"reason\":\"\",\"subshaders\":[],\"keywords\":[]}";
        }

        string CallPassInfo(string name)
        {
            return m_PassInfos.TryGetValue(name, out var json)
                ? json
                : "{\"shader\":\"\",\"found\":false,\"tags\":{},\"passes\":[]}";
        }

        void RegisterShader(string name, bool supportsInstancing, bool transient = false)
        {
            string sets = supportsInstancing ? "[[\"\",\"INSTANCING_ON\"]]" : "[]";
            m_Shaders[name] = "{\"found\":true,\"subshaders_known\":" + (!transient ? "true" : "false")
                + ",\"keywords_known\":true,\"transient\":" + (transient ? "true" : "false") + ",\"reason\":\"\","
                + "\"subshaders\":[{\"lod\":100,\"runs\":true,\"tags\":[],\"passes\":[{\"name\":\"ForwardLit\",\"tags\":[],\"instancing\":"
                + (supportsInstancing ? "true" : "false")
                + ",\"keyword_sets\":" + sets + "}]}],\"keywords\":[]}";
        }

        void RegisterDependencies(string shaderName, string baseMapShaderName)
        {
            m_PassInfos[shaderName] = "{\"shader\":\"" + shaderName + "\",\"found\":true,\"tags\":{},\"dependencies\":{\"BaseMapShader\":\""
                + baseMapShaderName + "\",\"BaseMapGenShader\":\"" + baseMapShaderName
                + "\"},\"passes\":[{\"name\":\"ForwardLit\",\"tags\":{}}]}";
        }

        (Terrain Terrain, TerrainData Data, Camera Camera) MakeScene(string shaderName, bool supportsInstancing, int resolution = 33)
        {
            RegisterShader(shaderName, supportsInstancing);
            var shader = ShaderUtil.CreateShaderAsset(
                $"Shader \"{shaderName}\" {{ Properties {{ _TerrainHeightmapTexture(\"\", 2D) = \"\" {{}} _TerrainNormalmapTexture(\"\", 2D) = \"\" {{}} _TerrainHeightmapRecipSize(\"\", Vector) = (0,0,0,0) _TerrainHeightmapScale(\"\", Vector) = (0,0,0,0) }} SubShader {{ Pass {{ }} }} }}");
            m_Objects.Add(shader);
            var material = new Material(shader) { name = shaderName + " Mat" };
            m_Objects.Add(material);

            var data = new TerrainData { heightmapResolution = resolution, size = new Vector3(32f, 16f, 32f) };
            m_Objects.Add(data);
            var heights = new float[resolution, resolution];
            for (int z = 0; z < resolution; z++)
                for (int x = 0; x < resolution; x++)
                    heights[z, x] = 0.25f + 0.5f * (z / (float)(resolution - 1));
            data.SetHeights(0, 0, heights);

            var go = new GameObject("InstancedTerrain");
            m_Objects.Add(go);
            go.SetActive(false);
            var terrain = go.AddComponent<Terrain>();
            terrain.allowAutoConnect = false;
            terrain.terrainData = data;
            terrain.materialTemplate = material;
            terrain.heightmapPixelError = 1f;
            go.SetActive(true);

            var camGo = new GameObject("Cam");
            m_Objects.Add(camGo);
            camGo.transform.SetPositionAndRotation(new Vector3(16f, 10f, -10f), Quaternion.Euler(20f, 0f, 0f));
            var camera = camGo.AddComponent<Camera>();
            return (terrain, data, camera);
        }

        static FrameBuilder.CameraContext MakeCameraContext(Camera camera) => new FrameBuilder.CameraContext
        {
            Camera = camera,
            Position = camera.transform.position,
            Forward = camera.transform.forward,
            View = camera.worldToCameraMatrix,
            Projection = camera.projectionMatrix,
            Viewport = new Rect(0f, 0f, 320f, 180f),
            Orthographic = false,
        };

        [Fact]
        public void InstancedDrawsBindTexturesParametersAndPatchData()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var (terrain, data, camera) = MakeScene("Test/TerrainInstancedOk", supportsInstancing: true, resolution: 33);
            terrain.drawInstanced = true;

            var draws = new List<FrameBuilder.DrawItem>();
            terrain.Renderer.CollectDraws(MakeCameraContext(camera), draws);

            Assert.NotEmpty(draws);
            var passMat = Assert.Single(terrain.Renderer.PassesForTest);
            Assert.Same(data.heightmapTexture, passMat.GetTexture("_TerrainHeightmapTexture"));
            Assert.Same(terrain.normalmapTexture, passMat.GetTexture("_TerrainNormalmapTexture"));

            var recip = passMat.GetVector("_TerrainHeightmapRecipSize");
            Assert.Equal(1f / 33f, recip.x, 5);
            Assert.Equal(1f / 33f, recip.y, 5);
            Assert.Equal(1f / 32f, recip.z, 5);
            Assert.Equal(1f / 32f, recip.w, 5);

            var hmScale = passMat.GetVector("_TerrainHeightmapScale");
            Assert.Equal(data.heightmapScale.x, hmScale.x, 5);
            Assert.Equal(data.heightmapScale.y / (TerrainData.MaxHeight / 65535f), hmScale.y, 4);
            Assert.Equal(data.heightmapScale.z, hmScale.z, 5);
            Assert.Equal(0f, hmScale.w, 5);

            int patchId = Shader.PropertyToID("_TerrainPatchInstanceData");
            foreach (var draw in draws)
            {
                Assert.True(draw.Setup.HasValue);
                Assert.Equal(1u, draw.Setup.Value.Instances);
                Assert.Equal(0u, draw.Setup.Value.MeshInstance);
                Assert.Equal(1u, draw.Setup.Value.MeshInstanceCount);
                Assert.NotNull(draw.Properties);
                Assert.True(draw.Properties.TryGetValue(patchId, out var raw));
                var v = Assert.IsType<Vector4>(raw);
                Assert.True(v.z >= 1f);
            }
        }

        [Fact]
        public void RuntimeToggleAndSetHeightsRefreshBindings()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var (terrain, data, camera) = MakeScene("Test/TerrainInstancedToggle", supportsInstancing: true, resolution: 33);
            var ctx = MakeCameraContext(camera);
            var draws = new List<FrameBuilder.DrawItem>();

            // Initially non-instanced.
            terrain.drawInstanced = false;
            terrain.Renderer.CollectDraws(ctx, draws);
            Assert.NotEmpty(draws);
            Assert.All(draws, d => { Assert.False(d.Setup.HasValue); Assert.Null(d.Properties); });

            // Enable instancing.
            draws.Clear();
            terrain.drawInstanced = true;
            terrain.Renderer.CollectDraws(ctx, draws);
            Assert.NotEmpty(draws);
            Assert.All(draws, d => Assert.True(d.Setup.HasValue));
            var hmBefore = data.heightmapTexture;
            var nmBefore = terrain.normalmapTexture;
            Assert.Same(hmBefore, terrain.Renderer.PassesForTest[0].GetTexture("_TerrainHeightmapTexture"));
            Assert.Same(nmBefore, terrain.Renderer.PassesForTest[0].GetTexture("_TerrainNormalmapTexture"));

            // Mutate heights while instanced: next CollectDraws refreshes heightmap RT and normalmap version.
            int verBefore = terrain.m_NormalmapVersion;
            data.SetHeights(10, 10, new float[,] { { 0.9f } });
            draws.Clear();
            terrain.Renderer.CollectDraws(ctx, draws);
            var hmAfter = data.heightmapTexture;
            Assert.NotSame(hmBefore, hmAfter);
            Assert.Same(hmAfter, terrain.Renderer.PassesForTest[0].GetTexture("_TerrainHeightmapTexture"));
            Assert.NotEqual(verBefore, terrain.m_NormalmapVersion);

            // Disable instancing again: reverts to non-instanced mesh draws.
            draws.Clear();
            terrain.drawInstanced = false;
            terrain.Renderer.CollectDraws(ctx, draws);
            Assert.NotEmpty(draws);
            Assert.All(draws, d => { Assert.False(d.Setup.HasValue); Assert.Null(d.Properties); });
        }

        [Fact]
        public void TransientShaderDeclarationRetriesWhenDeclarationsBecomeKnown()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var (terrain, _, camera) = MakeScene("Test/TerrainTransient", supportsInstancing: false, resolution: 33);
            RegisterShader("Test/TerrainTransient", supportsInstancing: false, transient: true);
            ShaderDeclarations.ResetForTests();
            ShaderDeclarations.s_FrameForTests = 1;
            terrain.drawInstanced = true;

            var draws = new List<FrameBuilder.DrawItem>();
            terrain.Renderer.CollectDraws(MakeCameraContext(camera), draws);
            Assert.NotEmpty(draws);
            Assert.All(draws, d => Assert.False(d.Setup.HasValue));

            // Next frame: host declarations resolve with INSTANCING_ON; renderer must retry and enable instancing.
            RegisterShader("Test/TerrainTransient", supportsInstancing: true, transient: false);
            ShaderDeclarations.s_FrameForTests = 2;
            draws.Clear();
            terrain.Renderer.CollectDraws(MakeCameraContext(camera), draws);
            Assert.NotEmpty(draws);
            Assert.All(draws, d => Assert.True(d.Setup.HasValue));
        }

        [Fact]
        public void PartialTransientResolutionBindsNewlyInstancedBaseAndPassMaterials()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            const string splatName = "Test/TerrainMixedSplat";
            const string baseName = "Test/TerrainMixedBase";
            var baseShader = ShaderUtil.CreateShaderAsset(
                $"Shader \"{baseName}\" {{ Properties {{ _TerrainHeightmapTexture(\"\", 2D) = \"\" {{}} _TerrainNormalmapTexture(\"\", 2D) = \"\" {{}} _TerrainHeightmapRecipSize(\"\", Vector) = (0,0,0,0) _TerrainHeightmapScale(\"\", Vector) = (0,0,0,0) }} SubShader {{ Pass {{ }} }} }}");
            m_Objects.Add(baseShader);
            RegisterDependencies(splatName, baseName);

            // Case 1: splat shader resolves on frame 1 while base-map shader is transient.
            RegisterShader(splatName, supportsInstancing: true, transient: false);
            RegisterShader(baseName, supportsInstancing: false, transient: true);
            var (terrain, data, camera) = MakeScene(splatName, supportsInstancing: true, resolution: 33);
            terrain.drawInstanced = true;
            terrain.basemapDistance = 0f;

            var draws = new List<FrameBuilder.DrawItem>();
            terrain.Renderer.CollectDraws(MakeCameraContext(camera), draws);
            var baseMat = terrain.Renderer.BaseMaterialForTest;
            Assert.NotNull(baseMat);
            Assert.Same(data.heightmapTexture, terrain.Renderer.PassesForTest[0].GetTexture("_TerrainHeightmapTexture"));
            Assert.Null(baseMat.GetTexture("_TerrainHeightmapTexture"));
            Assert.All(draws, d => Assert.False(d.Setup.HasValue));

            // Frame 2: base-map shader resolves with INSTANCING_ON; m_BaseMaterial must now be bound.
            RegisterShader(baseName, supportsInstancing: true, transient: false);
            ShaderDeclarations.s_FrameForTests = 2;
            draws.Clear();
            terrain.Renderer.CollectDraws(MakeCameraContext(camera), draws);
            Assert.NotEmpty(draws);
            Assert.All(draws, d => Assert.True(d.Setup.HasValue));
            Assert.Same(data.heightmapTexture, baseMat.GetTexture("_TerrainHeightmapTexture"));
            Assert.Same(terrain.normalmapTexture, baseMat.GetTexture("_TerrainNormalmapTexture"));
            Assert.Equal(1f / 33f, baseMat.GetVector("_TerrainHeightmapRecipSize").x, 5);
            Assert.True(baseMat.GetVector("_TerrainHeightmapScale").y > 0f);

            // Case 2: base-map shader resolves on frame 1 while splat shader is transient.
            const string splatName2 = "Test/TerrainMixedSplat2";
            const string baseName2 = "Test/TerrainMixedBase2";
            var baseShader2 = ShaderUtil.CreateShaderAsset(
                $"Shader \"{baseName2}\" {{ Properties {{ _TerrainHeightmapTexture(\"\", 2D) = \"\" {{}} _TerrainNormalmapTexture(\"\", 2D) = \"\" {{}} _TerrainHeightmapRecipSize(\"\", Vector) = (0,0,0,0) _TerrainHeightmapScale(\"\", Vector) = (0,0,0,0) }} SubShader {{ Pass {{ }} }} }}");
            m_Objects.Add(baseShader2);
            RegisterDependencies(splatName2, baseName2);
            RegisterShader(baseName2, supportsInstancing: true, transient: false);
            var (terrain2, data2, camera2) = MakeScene(splatName2, supportsInstancing: false, resolution: 33);
            RegisterShader(splatName2, supportsInstancing: false, transient: true);
            ShaderDeclarations.ResetForTests();
            ShaderDeclarations.s_FrameForTests = 1;
            terrain2.drawInstanced = true;
            terrain2.basemapDistance = 1000f;

            draws.Clear();
            terrain2.Renderer.CollectDraws(MakeCameraContext(camera2), draws);
            Assert.NotNull(terrain2.Renderer.BaseMaterialForTest);
            Assert.Same(data2.heightmapTexture, terrain2.Renderer.BaseMaterialForTest.GetTexture("_TerrainHeightmapTexture"));
            Assert.Null(terrain2.Renderer.PassesForTest[0].GetTexture("_TerrainHeightmapTexture"));
            Assert.All(draws, d => Assert.False(d.Setup.HasValue));

            RegisterShader(splatName2, supportsInstancing: true, transient: false);
            ShaderDeclarations.s_FrameForTests = 2;
            draws.Clear();
            terrain2.Renderer.CollectDraws(MakeCameraContext(camera2), draws);
            Assert.NotEmpty(draws);
            Assert.All(draws, d => Assert.True(d.Setup.HasValue));
            Assert.Same(data2.heightmapTexture, terrain2.Renderer.PassesForTest[0].GetTexture("_TerrainHeightmapTexture"));
            Assert.Same(terrain2.normalmapTexture, terrain2.Renderer.PassesForTest[0].GetTexture("_TerrainNormalmapTexture"));
        }

        [Fact]
        public void FallbackOrInactiveSubShaderWithInstancingDoesNotEnableInstancing()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            const string fallbackName = "Test/TerrainNonInstWithInstFallback";
            var (terrain, data, camera) = MakeScene(fallbackName, supportsInstancing: false, resolution: 33);
            // SubShader 0 (active under UniversalPipeline, LOD 200) has no INSTANCING_ON;
            // SubShader 1 (Fallback / alternative pipeline, LOD 100) offers INSTANCING_ON.
            m_Shaders[fallbackName] = "{\"found\":true,\"subshaders_known\":true,\"keywords_known\":true,\"transient\":false,\"reason\":\"\","
                + "\"subshaders\":["
                + "{\"lod\":200,\"runs\":true,\"tags\":[[\"RenderPipeline\",\"UniversalPipeline\"]],\"passes\":[{\"name\":\"Custom\",\"tags\":[],\"instancing\":false,\"keyword_sets\":[]}]},"
                + "{\"lod\":100,\"runs\":true,\"tags\":[],\"passes\":[{\"name\":\"FallbackLit\",\"tags\":[],\"instancing\":true,\"keyword_sets\":[[\"\",\"INSTANCING_ON\"]]}]}"
                + "],\"keywords\":[]}";
            ShaderDeclarations.ResetForTests();
            Shader.globalRenderPipeline = "UniversalPipeline";
            terrain.drawInstanced = true;

            var draws = new List<FrameBuilder.DrawItem>();
            terrain.Renderer.CollectDraws(MakeCameraContext(camera), draws);
            Assert.NotEmpty(draws);
            Assert.All(draws, d => { Assert.False(d.Setup.HasValue); Assert.Null(d.Properties); });

            // Switching globalRenderPipeline to built-in ("") skips the URP SubShader and activates the instanced SubShader.
            Shader.globalRenderPipeline = "";
            draws.Clear();
            terrain.Renderer.CollectDraws(MakeCameraContext(camera), draws);
            Assert.NotEmpty(draws);
            Assert.All(draws, d => Assert.True(d.Setup.HasValue));
            Assert.Same(data.heightmapTexture, terrain.Renderer.PassesForTest[0].GetTexture("_TerrainHeightmapTexture"));

            // Switching back to URP and capping shader.maximumLOD below 200 also activates SubShader 1 (LOD 100).
            Shader.globalRenderPipeline = "UniversalPipeline";
            draws.Clear();
            terrain.Renderer.CollectDraws(MakeCameraContext(camera), draws);
            Assert.All(draws, d => Assert.False(d.Setup.HasValue));

            terrain.materialTemplate.shader.maximumLOD = 150;
            draws.Clear();
            terrain.Renderer.CollectDraws(MakeCameraContext(camera), draws);
            Assert.NotEmpty(draws);
            Assert.All(draws, d => Assert.True(d.Setup.HasValue));
        }

        [Fact]
        public void ShaderWithoutInstancingFallsBackToMeshPatches()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var (terrain, _, camera) = MakeScene("Test/TerrainNoInstancing", supportsInstancing: false, resolution: 33);
            terrain.drawInstanced = true;

            var draws = new List<FrameBuilder.DrawItem>();
            terrain.Renderer.CollectDraws(MakeCameraContext(camera), draws);

            Assert.NotEmpty(draws);
            Assert.All(draws, d => { Assert.False(d.Setup.HasValue); Assert.Null(d.Properties); });
        }

        [Fact]
        public void UnmeasuredReleaseFamilyUsesMeshPatchFallbackWithoutTouchingHeightmapTexture()
        {
            using var release = TestRelease.Pin(TestRelease.Unmeasured);
            Assert.False(Compat.TerrainInstancedRenderingMeasured);
            var (terrain, _, camera) = MakeScene("Test/TerrainUnmeasured", supportsInstancing: true, resolution: 33);
            terrain.drawInstanced = true;

            var draws = new List<FrameBuilder.DrawItem>();
            terrain.Renderer.CollectDraws(MakeCameraContext(camera), draws);

            Assert.NotEmpty(draws);
            Assert.All(draws, d => { Assert.False(d.Setup.HasValue); Assert.Null(d.Properties); });
        }

        [Fact]
        public void ApplyPerObjectLightsPreservesPatchDataAndHonorsBlockOverrides()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var (terrain, data, camera) = MakeScene("Test/TerrainLights", supportsInstancing: true, resolution: 65);
            // Force multiple LOD-0 patches so ApplyPerObjectLights visits multiple distinct patch dictionaries.
            var bumpy = new float[65, 65];
            for (int z = 0; z < 65; z++)
                for (int x = 0; x < 65; x++)
                    bumpy[z, x] = 0.5f + 0.35f * Mathf.Sin(x * 0.6f) * Mathf.Cos(z * 0.6f);
            data.SetHeights(0, 0, bumpy);
            terrain.drawInstanced = true;

            var draws = new List<FrameBuilder.DrawItem>();
            terrain.Renderer.CollectDraws(MakeCameraContext(camera), draws);
            Assert.True(draws.Count > 1, "expected multiple instanced terrain patches");

            int patchId = Shader.PropertyToID("_TerrainPatchInstanceData");
            int lightDataId = Shader.PropertyToID("unity_LightData");
            var expectedPatches = new Vector4[draws.Count];
            for (int i = 0; i < draws.Count; i++)
                expectedPatches[i] = (Vector4)draws[i].Properties[patchId];

            using var lights = new Unity.Collections.NativeArray<VisibleLight>(0, Unity.Collections.Allocator.Temp);
            var culling = new CullingData { Lights = lights };
            FrameBuilder.ApplyPerObjectLights(culling, draws, mainLight: -1, lightmaps: false);

            for (int i = 0; i < draws.Count; i++)
            {
                Assert.True(draws[i].Properties.TryGetValue(patchId, out var rawPatch));
                Assert.Equal(expectedPatches[i], (Vector4)rawPatch);
                Assert.True(draws[i].Properties.ContainsKey(lightDataId));
            }

            // A MaterialPropertyBlock setting unity_LightData still overrides per-object lights on instanced patches.
            var block = new MaterialPropertyBlock();
            var customLightData = new Vector4(3f, 2f, 0f, 0f);
            block.SetVector(lightDataId, customLightData);
            terrain.SetSplatMaterialPropertyBlock(block);
            draws.Clear();
            terrain.Renderer.CollectDraws(MakeCameraContext(camera), draws);
            FrameBuilder.ApplyPerObjectLights(culling, draws, mainLight: -1, lightmaps: false);
            for (int i = 0; i < draws.Count; i++)
            {
                Assert.True(draws[i].Properties.TryGetValue(patchId, out var rawPatch));
                Assert.Equal(expectedPatches[i], (Vector4)rawPatch);
                Assert.Equal(customLightData, (Vector4)draws[i].Properties[lightDataId]);
            }

            // Inside a DrawPropertyPool scope, repeated calls reuse pooled dictionaries without allocating new ones.
            var firstPassDicts = new Dictionary<int, object>[draws.Count];
            using (DrawPropertyPool.Begin())
            {
                draws.Clear();
                terrain.Renderer.CollectDraws(MakeCameraContext(camera), draws);
                FrameBuilder.ApplyPerObjectLights(culling, draws, mainLight: -1, lightmaps: false);
                for (int i = 0; i < draws.Count; i++) firstPassDicts[i] = draws[i].Properties;
            }
            using (DrawPropertyPool.Begin())
            {
                draws.Clear();
                terrain.Renderer.CollectDraws(MakeCameraContext(camera), draws);
                FrameBuilder.ApplyPerObjectLights(culling, draws, mainLight: -1, lightmaps: false);
                for (int i = 0; i < draws.Count; i++)
                {
                    Assert.Same(firstPassDicts[i], draws[i].Properties);
                    Assert.Equal(expectedPatches[i], (Vector4)draws[i].Properties[patchId]);
                }
            }
        }

        [Fact]
        public void StandaloneBundleShaderDeclarationsEnableInstancedTerrainAndNegativeControlFallsBack()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            Shader.globalRenderPipeline = "UniversalPipeline";

            // Exact JSON shape emitted by ShaderBundle::shader_declarations_json for a URP terrain shader.
            const string instancedName = "Test/StandaloneTerrainInstanced";
            m_Shaders[instancedName] =
                "{\"found\":true,\"supported\":true,\"subshaders_known\":true,\"serialized_subshaders_known\":true,\"serialized_subshader_count\":1,"
                + "\"subshaders\":[{\"tags\":[[\"RenderPipeline\",\"UniversalPipeline\"],[\"RenderType\",\"Opaque\"]],\"lod\":0,\"runs\":true,"
                + "\"passes\":[{\"name\":\"ForwardLit\",\"tags\":[[\"LightMode\",\"UniversalForward\"]],\"keyword_sets\":[[\"INSTANCING_ON\"],[\"_NORMALMAP\"]],"
                + "\"keyword_sets_reason\":\"\",\"keyword_sets_transient\":false,\"instancing\":true,\"procedural_instancing\":false,\"is_grab_pass\":false}]}],"
                + "\"keywords_known\":true,\"keywords\":[{\"name\":\"INSTANCING_ON\",\"local\":false,\"dynamic\":false}]}";

            var shader = ShaderUtil.CreateShaderAsset(
                $"Shader \"{instancedName}\" {{ Properties {{ _TerrainHeightmapTexture(\"\", 2D) = \"\" {{}} _TerrainNormalmapTexture(\"\", 2D) = \"\" {{}} _TerrainHeightmapRecipSize(\"\", Vector) = (0,0,0,0) _TerrainHeightmapScale(\"\", Vector) = (0,0,0,0) }} SubShader {{ Tags {{ \"RenderPipeline\"=\"UniversalPipeline\" }} Pass {{ }} }} }}");
            m_Objects.Add(shader);
            var material = new Material(shader) { name = "StandaloneTerrainMat" };
            m_Objects.Add(material);
            var data = new TerrainData { heightmapResolution = 33, size = new Vector3(32f, 16f, 32f) };
            m_Objects.Add(data);
            var go = new GameObject("StandaloneTerrain");
            m_Objects.Add(go);
            go.SetActive(false);
            var terrain = go.AddComponent<Terrain>();
            terrain.allowAutoConnect = false;
            terrain.terrainData = data;
            terrain.materialTemplate = material;
            terrain.drawInstanced = true;
            go.SetActive(true);

            var camGo = new GameObject("CamStandalone");
            m_Objects.Add(camGo);
            camGo.transform.SetPositionAndRotation(new Vector3(16f, 10f, -10f), Quaternion.Euler(20f, 0f, 0f));
            var camera = camGo.AddComponent<Camera>();

            var draws = new List<FrameBuilder.DrawItem>();
            terrain.Renderer.CollectDraws(MakeCameraContext(camera), draws);
            Assert.NotEmpty(draws);
            Assert.All(draws, d => Assert.True(d.Setup.HasValue));
            Assert.Empty(terrain.Renderer.PatchesOf(data).Meshes);

            // Negative control: standalone declarations JSON lacking INSTANCING_ON falls back cleanly.
            const string noInstName = "Test/StandaloneTerrainNoInstancing";
            m_Shaders[noInstName] =
                "{\"found\":true,\"supported\":true,\"subshaders_known\":true,\"serialized_subshaders_known\":true,\"serialized_subshader_count\":1,"
                + "\"subshaders\":[{\"tags\":[[\"RenderPipeline\",\"UniversalPipeline\"]],\"lod\":0,\"runs\":true,"
                + "\"passes\":[{\"name\":\"ForwardLit\",\"tags\":[[\"LightMode\",\"UniversalForward\"]],\"keyword_sets\":[],"
                + "\"keyword_sets_reason\":\"\",\"keyword_sets_transient\":false,\"instancing\":false,\"procedural_instancing\":false,\"is_grab_pass\":false}]}],"
                + "\"keywords_known\":false,\"keywords\":[]}";
            var noInstShader = ShaderUtil.CreateShaderAsset(
                $"Shader \"{noInstName}\" {{ SubShader {{ Tags {{ \"RenderPipeline\"=\"UniversalPipeline\" }} Pass {{ }} }} }}");
            m_Objects.Add(noInstShader);
            var noInstMat = new Material(noInstShader) { name = "StandaloneTerrainNoInstMat" };
            m_Objects.Add(noInstMat);
            terrain.materialTemplate = noInstMat;

            draws.Clear();
            terrain.Renderer.CollectDraws(MakeCameraContext(camera), draws);
            Assert.NotEmpty(draws);
            Assert.All(draws, d => { Assert.False(d.Setup.HasValue); Assert.Null(d.Properties); });
            Assert.NotEmpty(terrain.Renderer.PatchesOf(data).Meshes);
        }

        [Fact]
        public void NonInstancedFallbackPatchMeshCacheStaysBoundedWhenEvictingUnusedMeshes()
        {
            using var release = TestRelease.Pin(TestRelease.Measured);
            var (terrain, data, camera) = MakeScene("Test/TerrainFallbackCap", supportsInstancing: false, resolution: 33);
            terrain.drawInstanced = false;
            var draws = new List<FrameBuilder.DrawItem>();
            terrain.Renderer.CollectDraws(MakeCameraContext(camera), draws);
            var tree = terrain.Renderer.PatchesOf(data);
            Assert.NotEmpty(tree.Meshes);

            // Inject synthetic stale fallback patch entries above MaxCachedFallbackPatchMeshes.
            int cap = TerrainRenderer.MaxCachedFallbackPatchMeshes;
            for (int k = 0; k < cap + 40; k++)
            {
                long syntheticKey = 1_000_000L + k;
                var m = new Mesh { name = "StaleTerrainPatch", hideFlags = HideFlags.HideAndDontSave };
                tree.Meshes[syntheticKey] = m;
                tree.MeshUseStamp[syntheticKey] = 0;
            }
            Assert.True(tree.Meshes.Count > cap);

            // Move camera slightly to force patch cache rebuild & trim.
            camera.transform.position += new Vector3(0.5f, 0f, 0f);
            draws.Clear();
            terrain.Renderer.CollectDraws(MakeCameraContext(camera), draws);
            Assert.True(tree.Meshes.Count <= cap, $"Expected fallback patch cache <= {cap}, got {tree.Meshes.Count}");
        }
    }
}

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
        readonly List<Object> m_Objects = new List<Object>();
        readonly Func<string, string, string> m_PrevCall;
        readonly int? m_PrevFrame;

        public TerrainInstancedTests()
        {
            m_PrevCall = ShaderDeclarations.s_CallForTests;
            m_PrevFrame = ShaderDeclarations.s_FrameForTests;
            ShaderDeclarations.ResetForTests();
            ShaderDeclarations.s_FrameForTests = 1;
            ShaderDeclarations.s_CallForTests = Call;
        }

        public void Dispose()
        {
            foreach (var o in m_Objects)
                if (o != null) Object.DestroyImmediate(o);
            ShaderDeclarations.s_CallForTests = m_PrevCall;
            ShaderDeclarations.s_FrameForTests = m_PrevFrame;
            ShaderDeclarations.ResetForTests();
        }

        string Call(string method, string request)
        {
            using var document = JsonDocument.Parse(request);
            return method == "shader-declarations" && m_Shaders.TryGetValue(document.RootElement.GetProperty("name").GetString(), out var s)
                ? s
                : "{\"found\":false,\"subshaders_known\":false,\"keywords_known\":false,\"transient\":false,\"reason\":\"\",\"subshaders\":[],\"keywords\":[]}";
        }

        void RegisterShader(string name, bool supportsInstancing, bool transient = false)
        {
            string sets = supportsInstancing ? "[[\"\",\"INSTANCING_ON\"]]" : "[]";
            m_Shaders[name] = "{\"found\":true,\"subshaders_known\":" + (!transient ? "true" : "false")
                + ",\"keywords_known\":true,\"transient\":" + (transient ? "true" : "false") + ",\"reason\":\"\","
                + "\"subshaders\":[{\"tags\":[],\"passes\":[{\"name\":\"ForwardLit\",\"tags\":[],\"instancing\":"
                + (supportsInstancing ? "true" : "false")
                + ",\"keyword_sets\":" + sets + "}]}],\"keywords\":[]}";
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
        }
    }
}

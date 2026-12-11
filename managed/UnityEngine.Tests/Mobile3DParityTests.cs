using System;
using Unbound.Runtime;
using Unity.Collections;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Engine")]
    public class Mobile3DParityTests
    {
        [Fact]
        public void RenderTextureOffscreenLifecycleAndCameraTargetControl()
        {
            var rt = new RenderTexture(256, 128, 24);
            var camGo = new GameObject("OffscreenCam");
            var screenGo = new GameObject("ScreenCam");
            try
            {
                var offCam = camGo.AddComponent<Camera>();
                var screenCam = screenGo.AddComponent<Camera>();

                Assert.Equal(256, rt.width);
                Assert.Equal(128, rt.height);
                Assert.Equal(24, rt.depth);
                Assert.True(rt.Create());
                Assert.True(rt.IsCreated());

                offCam.targetTexture = rt;
                Assert.Same(rt, offCam.targetTexture);
                // Control: screen camera has null targetTexture and renders to the main display.
                Assert.Null(screenCam.targetTexture);

                var prevActive = RenderTexture.active;
                RenderTexture.active = rt;
                Assert.Same(rt, RenderTexture.active);
                RenderTexture.active = prevActive;

                rt.Release();
                Assert.False(rt.IsCreated());
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(camGo);
                UnityEngine.Object.DestroyImmediate(screenGo);
                UnityEngine.Object.DestroyImmediate(rt);
            }
        }

        [Theory]
        [InlineData("Skybox/Procedural", (int)MobileSkyboxKind.Procedural)]
        [InlineData("Skybox/6 Sided", (int)MobileSkyboxKind.SixSided)]
        [InlineData("Skybox/Cubemap", (int)MobileSkyboxKind.Cubemap)]
        [InlineData("Skybox/Panoramic", (int)MobileSkyboxKind.Panoramic)]
        [InlineData("Custom/NightSkybox", (int)MobileSkyboxKind.Procedural)]
        [InlineData("Standard", (int)MobileSkyboxKind.None)]
        [InlineData("Universal Render Pipeline/Lit", (int)MobileSkyboxKind.None)]
        [InlineData("Unlit/Texture", (int)MobileSkyboxKind.None)]
        public void SkyboxKindClassifierCoversAllSkyboxShadersAndNonSkyboxControls(
            string shaderName,
            int expected)
        {
            var shader = Shader.Create(shaderName, 1000);
            var mat = new Material(shader);
            try
            {
                Assert.Equal((MobileSkyboxKind)expected, ShaderLab.ClassifySkyboxKind(mat));
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(mat);
                UnityEngine.Object.DestroyImmediate(shader);
            }
        }

        [Fact]
        public void SkyboxOfCameraPrefersEnabledSkyboxComponentOverRenderSettingsFallback()
        {
            var prevSky = RenderSettings.skybox;
            var globalMat = new Material(Shader.Create("Skybox/Procedural", 1000));
            var overrideMat = new Material(Shader.Create("Skybox/Panoramic", 1000));
            var camGo = new GameObject("SkyboxCam");
            try
            {
                RenderSettings.skybox = globalMat;
                var cam = camGo.AddComponent<Camera>();
                Assert.Same(globalMat, Skybox.Of(cam));

                var sb = camGo.AddComponent<Skybox>();
                sb.material = overrideMat;
                Assert.Same(overrideMat, Skybox.Of(cam));

                // Control: disabling the per-camera Skybox component falls back to RenderSettings.skybox.
                sb.enabled = false;
                Assert.Same(globalMat, Skybox.Of(cam));
            }
            finally
            {
                RenderSettings.skybox = prevSky;
                UnityEngine.Object.DestroyImmediate(camGo);
                UnityEngine.Object.DestroyImmediate(globalMat);
                UnityEngine.Object.DestroyImmediate(overrideMat);
            }
        }

        [Fact]
        public void MobileParticleAndTrailDepthAndBlendStateWithOpaqueControl()
        {
            var ps = default(ShaderPassState);

            // 1. URP Particles/Unlit Additive via _SrcBlend=5 (SrcAlpha), _DstBlend=1 (One).
            var additiveShader = Shader.Create("Universal Render Pipeline/Particles/Unlit", 3000);
            var additiveMat = new Material(additiveShader);
            additiveMat.SetFloat("_Surface", 1f);
            additiveMat.SetFloat("_SrcBlend", 5f);
            additiveMat.SetFloat("_DstBlend", 1f);

            // 2. URP Particles/Unlit Additive via _Blend=2 with default opaque factors (1,0).
            var urpBlendMat = new Material(additiveShader);
            urpBlendMat.SetFloat("_Surface", 1f);
            urpBlendMat.SetFloat("_SrcBlend", 1f);
            urpBlendMat.SetFloat("_DstBlend", 0f);
            urpBlendMat.SetFloat("_Blend", 2f);

            // 3. URP Transparent Alpha via _Surface=1, _Blend=0.
            var alphaMat = new Material(additiveShader);
            alphaMat.SetFloat("_Surface", 1f);
            alphaMat.SetFloat("_Blend", 0f);

            // 4. Control: opaque 3D URP Lit mesh writes depth and uses blend mode 1 (Opaque).
            var litShader = Shader.Create("Universal Render Pipeline/Lit", 2000);
            var opaqueMat = new Material(litShader);
            try
            {
                byte addBlend = ShaderLab.ResolveMobileBlendMode(
                    additiveShader.name, ps, additiveMat, 3000, isCanvas: false, isParticleOrTrail: true);
                Assert.Equal((byte)3, addBlend); // Additive
                var addDepth = ShaderLab.ResolveMobileDepthState(
                    ps, additiveMat, 3000, addBlend, isOverlay: false, isCanvas: false, isParticleOrTrail: true);
                Assert.False(addDepth.DepthWrite);
                Assert.Equal((byte)4, addDepth.DepthComp); // LessEqual

                byte urpAddBlend = ShaderLab.ResolveMobileBlendMode(
                    additiveShader.name, ps, urpBlendMat, 3000, isCanvas: false, isParticleOrTrail: true);
                Assert.Equal((byte)3, urpAddBlend);

                byte alphaBlend = ShaderLab.ResolveMobileBlendMode(
                    additiveShader.name, ps, alphaMat, 3000, isCanvas: false, isParticleOrTrail: true);
                Assert.Equal((byte)0, alphaBlend); // Alpha
                var alphaDepth = ShaderLab.ResolveMobileDepthState(
                    ps, alphaMat, 3000, alphaBlend, isOverlay: false, isCanvas: false, isParticleOrTrail: true);
                Assert.False(alphaDepth.DepthWrite);
                Assert.Equal((byte)4, alphaDepth.DepthComp);

                byte opaqueBlend = ShaderLab.ResolveMobileBlendMode(
                    litShader.name, ps, opaqueMat, 2000, isCanvas: false, isParticleOrTrail: false);
                Assert.Equal((byte)1, opaqueBlend); // Opaque
                var opaqueDepth = ShaderLab.ResolveMobileDepthState(
                    ps, opaqueMat, 2000, opaqueBlend, isOverlay: false, isCanvas: false, isParticleOrTrail: false);
                Assert.True(opaqueDepth.DepthWrite);
                Assert.Equal((byte)4, opaqueDepth.DepthComp);
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(additiveMat);
                UnityEngine.Object.DestroyImmediate(urpBlendMat);
                UnityEngine.Object.DestroyImmediate(alphaMat);
                UnityEngine.Object.DestroyImmediate(opaqueMat);
                UnityEngine.Object.DestroyImmediate(additiveShader);
                UnityEngine.Object.DestroyImmediate(litShader);
            }
        }

        [Fact]
        public void ShaderGraphSynthesisPreservesLitUnlitAndTransparentBlendModes()
        {
            const string litOpaqueJson = "{\"m_Type\":\"UnityEditor.Rendering.Universal.ShaderGraph.UniversalLitSubTarget\",\"m_SurfaceType\":0}";
            string litSrc = ShaderLab.SynthesizeFromShaderGraph("Shader Graphs/CharacterLit", litOpaqueJson);
            var litPs = ShaderLab.ParsePassState(litSrc);
            Assert.Equal(2000, ShaderLab.Queue(litSrc));
            Assert.True(ShaderLab.IsLit3DShader("Shader Graphs/CharacterLit", litPs, isCanvas: false));

            const string unlitAlphaJson = "{\"m_Type\":\"UnityEditor.Rendering.Universal.ShaderGraph.UniversalUnlitSubTarget\",\"m_SurfaceType\":1,\"m_BlendMode\":0}";
            string alphaSrc = ShaderLab.SynthesizeFromShaderGraph("Shader Graphs/FogPlane", unlitAlphaJson);
            var alphaPs = ShaderLab.ParsePassState(alphaSrc);
            Assert.Equal(3000, ShaderLab.Queue(alphaSrc));
            Assert.False(ShaderLab.IsLit3DShader("Shader Graphs/FogPlane", alphaPs, isCanvas: false));
            Assert.True(alphaPs.HasBlend);
            Assert.Equal((byte)0, alphaPs.BlendMode); // Alpha
            Assert.True(alphaPs.HasZWrite);
            Assert.False(alphaPs.ZWrite);

            const string unlitAddJson = "{\"m_Type\":\"UnityEditor.Rendering.Universal.ShaderGraph.UniversalUnlitSubTarget\",\"m_SurfaceType\":1,\"m_BlendMode\":2}";
            string addSrc = ShaderLab.SynthesizeFromShaderGraph("Shader Graphs/Flame", unlitAddJson);
            var addPs = ShaderLab.ParsePassState(addSrc);
            Assert.Equal(3000, ShaderLab.Queue(addSrc));
            Assert.Equal((byte)3, addPs.BlendMode); // Additive
        }

        [Fact]
        public void MaterialResolveMobileAlbedoTextureHandlesUrpShaderGraphAndSkipsAuxMaps()
        {
            var shader = Shader.Create("Shader Graphs/ToonCustom", 2000);
            var mat = new Material(shader);
            var albedoTex = new Texture2D(4, 4);
            var normalTex = new Texture2D(4, 4);
            var baseTex = new Texture2D(4, 4);
            try
            {
                // Aux-only slots (normal/lightmap/AO/metallic/smoothness) must not be chosen as albedo.
                mat.SetTexture("_BumpMap", normalTex);
                mat.SetTexture("unity_Lightmaps", normalTex);
                mat.SetTexture("_AO", normalTex);
                mat.SetTexture("_Texture2D_AO", normalTex);
                mat.SetTexture("_Matallic_Smooth", normalTex);
                Assert.Null(mat.ResolveMobileAlbedoTexture());

                // Custom ShaderGraph texture property (e.g. Texture2D_D7D2919C) resolves cleanly.
                mat.SetTexture("Texture2D_D7D2919C", albedoTex);
                Assert.Same(albedoTex, mat.ResolveMobileAlbedoTexture());

                // Named ShaderGraph albedo slot (`_MainTexture`) beats generic Texture2D_* fallback.
                var mainTexture = new Texture2D(4, 4);
                try
                {
                    mat.SetTexture("_MainTexture", mainTexture);
                    Assert.Same(mainTexture, mat.ResolveMobileAlbedoTexture());
                }
                finally
                {
                    UnityEngine.Object.DestroyImmediate(mainTexture);
                }

                // URP _BaseMap takes priority over fallback custom slots.
                mat.SetTexture("_BaseMap", baseTex);
                Assert.Same(baseTex, mat.ResolveMobileAlbedoTexture());
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(mat);
                UnityEngine.Object.DestroyImmediate(shader);
                UnityEngine.Object.DestroyImmediate(albedoTex);
                UnityEngine.Object.DestroyImmediate(normalTex);
                UnityEngine.Object.DestroyImmediate(baseTex);
            }
        }

        [Fact]
        public unsafe void NativeArrayReadOnlyNonChecksCtorAndPlayerEditorUpdateControl()
        {
            int* raw = stackalloc int[3];
            raw[0] = 11;
            raw[1] = 22;
            raw[2] = 33;
            var ro = new NativeArray<int>.ReadOnly(raw, 3);
            Assert.Equal(3, ro.Length);
            Assert.Equal(11, ro[0]);
            Assert.Equal(33, ro[2]);

            // Control: in standalone Android player mode (Application.isEditor == false),
            // NativeInput.EditorUpdate() must be a safe no-op and never dispatch Editor update.
            bool prevAndroid = ProjectInfo.IsAndroidPlayer;
            try
            {
                ProjectInfo.IsAndroidPlayer = true;
                Assert.False(Application.isEditor);
                NativeInput.EditorUpdate();
            }
            finally
            {
                ProjectInfo.IsAndroidPlayer = prevAndroid;
            }
        }

        [Fact]
        public void StaticBatchDrawResolutionSlicesCombinedSubmeshesWithUnbatchedControl()
        {
            static Mesh MakeTri(float xOffset)
            {
                var m = new Mesh();
                m.vertices = new[]
                {
                    new Vector3(xOffset, 0f, 0f),
                    new Vector3(xOffset + 1f, 0f, 0f),
                    new Vector3(xOffset, 1f, 0f),
                };
                m.triangles = new[] { 0, 1, 2 };
                return m;
            }

            var mat = new Material(Shader.Create("Universal Render Pipeline/Lit", 2000));
            var goA = new GameObject("StaticA");
            var goB = new GameObject("StaticB");
            var goC = new GameObject("StaticC");
            var goDyn = new GameObject("DynamicControl");
            try
            {
                goA.transform.position = new Vector3(10f, 0f, 0f);
                goB.transform.position = new Vector3(20f, 0f, 0f);
                goC.transform.position = new Vector3(30f, 0f, 0f);
                goDyn.transform.position = new Vector3(5f, 2f, -3f);

                var mfA = goA.AddComponent<MeshFilter>(); mfA.sharedMesh = MakeTri(0f);
                var mrA = goA.AddComponent<MeshRenderer>(); mrA.sharedMaterial = mat;
                var mfB = goB.AddComponent<MeshFilter>(); mfB.sharedMesh = MakeTri(0f);
                var mrB = goB.AddComponent<MeshRenderer>(); mrB.sharedMaterial = mat;
                var mfC = goC.AddComponent<MeshFilter>(); mfC.sharedMesh = MakeTri(0f);
                var mrC = goC.AddComponent<MeshRenderer>(); mrC.sharedMaterial = mat;
                var mfD = goDyn.AddComponent<MeshFilter>(); mfD.sharedMesh = MakeTri(0f);
                var mrD = goDyn.AddComponent<MeshRenderer>(); mrD.sharedMaterial = mat;

                StaticBatchingUtility.Combine(new[] { goA, goB, goC }, staticBatchRoot: null);

                var combined = mfA.sharedMesh;
                Assert.NotNull(combined);
                Assert.Same(combined, mfB.sharedMesh);
                Assert.Same(combined, mfC.sharedMesh);
                Assert.Equal(3, combined.subMeshCount);
                Assert.Equal(9, combined.vertexCount);

                // Each statically batched renderer draws ONLY its 1 submesh slice with identity model matrix
                // (never all 3 submeshes and never double-transforming baked vertices).
                mrA.ResolveStaticBatchDraw(combined, out var modelA, out int countA, out bool combA);
                mrB.ResolveStaticBatchDraw(combined, out var modelB, out int countB, out bool combB);
                mrC.ResolveStaticBatchDraw(combined, out var modelC, out int countC, out bool combC);
                Assert.True(combA && combB && combC);
                Assert.Equal(1, countA);
                Assert.Equal(1, countB);
                Assert.Equal(1, countC);
                Assert.Equal(Matrix4x4.identity, modelA);
                Assert.Equal(Matrix4x4.identity, modelB);
                Assert.Equal(Matrix4x4.identity, modelC);

                int subA = mrA.ResolveSubmeshIndex(combined, 0, combA);
                int subB = mrB.ResolveSubmeshIndex(combined, 0, combB);
                int subC = mrC.ResolveSubmeshIndex(combined, 0, combC);
                Assert.Equal(3, new System.Collections.Generic.HashSet<int> { subA, subB, subC }.Count);

                // Submesh vertex slicing extracts only the 3 vertices belonging to subA (not all 9).
                Renderer.ComputeSubmeshVertexSlice(combined, subA, combined.vertexCount, 3, out int firstV, out int sliceV, out int idxOffset);
                Assert.Equal(3, sliceV);
                Assert.Equal(-firstV, idxOffset);

                // Control: unbatched renderer uses its own localToWorldMatrix and is not combined.
                mrD.ResolveStaticBatchDraw(mfD.sharedMesh, out var modelD, out int countD, out bool combD);
                Assert.False(combD);
                Assert.Equal(1, countD);
                Assert.Equal(goDyn.transform.localToWorldMatrix, modelD);
            }
            finally
            {
                UnityEngine.Object.DestroyImmediate(goA);
                UnityEngine.Object.DestroyImmediate(goB);
                UnityEngine.Object.DestroyImmediate(goC);
                UnityEngine.Object.DestroyImmediate(goDyn);
                UnityEngine.Object.DestroyImmediate(mat);
            }
        }
    }
}

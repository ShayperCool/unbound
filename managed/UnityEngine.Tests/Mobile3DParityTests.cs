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

                // Orthographic camera skybox cube scales to cover the orthographic viewport diagonal
                // instead of collapsing to the small perspective nearClipPlane * 2 cube.
                cam.orthographic = false;
                cam.nearClipPlane = 0.3f;
                Assert.True(ShaderLab.TryResolveMobileSkybox(cam, out var perspSky));
                cam.orthographic = true;
                cam.orthographicSize = 12f;
                cam.aspect = 16f / 9f;
                Assert.True(ShaderLab.TryResolveMobileSkybox(cam, out var orthoSky));
                Assert.True(orthoSky.CubeScale > perspSky.CubeScale);
                Assert.True(orthoSky.CubeScale >= 12f * (16f / 9f));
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

                // Parsed URP ShaderPassState with Blend [_SrcBlend] [_DstBlend] must still honor
                // _Blend=2 when _Surface=1 and serialized _SrcBlend/_DstBlend are default (1,0).
                var parsedPropBlendPs = ShaderLab.ParsePassState(
                    "Shader \"Universal Render Pipeline/Particles/Unlit\" { SubShader { Tags { \"Queue\"=\"Transparent\" } Pass { Blend [_SrcBlend] [_DstBlend] } } }");
                byte parsedUrpAddBlend = ShaderLab.ResolveMobileBlendMode(
                    additiveShader.name, parsedPropBlendPs, urpBlendMat, 3000, isCanvas: false, isParticleOrTrail: true);
                Assert.Equal((byte)3, parsedUrpAddBlend);

                byte alphaBlend = ShaderLab.ResolveMobileBlendMode(
                    additiveShader.name, ps, alphaMat, 3000, isCanvas: false, isParticleOrTrail: true);
                Assert.Equal((byte)0, alphaBlend); // Alpha
                var alphaDepth = ShaderLab.ResolveMobileDepthState(
                    ps, alphaMat, 3000, alphaBlend, isOverlay: false, isCanvas: false, isParticleOrTrail: true);
                Assert.False(alphaDepth.DepthWrite);
                Assert.Equal((byte)4, alphaDepth.DepthComp);

                // Opaque 3D mesh particle (queue=2000, _Surface=0) keeps Opaque blend + DepthWrite=true.
                byte opaqueParticleBlend = ShaderLab.ResolveMobileBlendMode(
                    litShader.name, ps, opaqueMat, 2000, isCanvas: false, isParticleOrTrail: true);
                Assert.Equal((byte)1, opaqueParticleBlend);
                var opaqueParticleDepth = ShaderLab.ResolveMobileDepthState(
                    ps, opaqueMat, 2000, opaqueParticleBlend, isOverlay: false, isCanvas: false, isParticleOrTrail: true);
                Assert.True(opaqueParticleDepth.DepthWrite);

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

            const string unlitMultJson = "{\n  \"m_Type\" : \"UniversalUnlitSubTarget\",\n  \"m_SurfaceType\" : 1,\n  \"m_BlendMode\" : 3\n}";
            string multSrc = ShaderLab.SynthesizeFromShaderGraph("Shader Graphs/ShadowTint", unlitMultJson);
            var multPs = ShaderLab.ParsePassState(multSrc);
            Assert.Equal(3000, ShaderLab.Queue(multSrc));
            Assert.Equal((byte)5, multPs.BlendMode); // Multiply
            Assert.True(multPs.HasZWrite && !multPs.ZWrite);
        }

        [Fact]
        public void MaterialResolveMobileAlbedoTextureHandlesUrpShaderGraphAndSkipsAuxMaps()
        {
            var shader = Shader.Create("Shader Graphs/ToonCustom", 2000);
            var mat = new Material(shader);
            var urpLitShader = Shader.Create("Universal Render Pipeline/Lit", 2000);
            var solidUrpMat = new Material(urpLitShader);
            var albedoTex = new Texture2D(4, 4);
            var normalTex = new Texture2D(4, 4);
            var baseTex = new Texture2D(4, 4);
            try
            {
                // Aux-only slots (normal/lightmap/AO/metallic/smoothness/specgloss/clearcoat) must not be chosen as albedo.
                mat.SetTexture("_BumpMap", normalTex);
                mat.SetTexture("unity_Lightmaps", normalTex);
                mat.SetTexture("_AO", normalTex);
                mat.SetTexture("_Texture2D_AO", normalTex);
                mat.SetTexture("_MetallicGlossMap", normalTex);
                mat.SetTexture("_SpecGlossMap", normalTex);
                mat.SetTexture("_ClearCoatMap", normalTex);
                Assert.Null(mat.ResolveMobileAlbedoTexture());

                // Solid-color URP Lit material with only auxiliary/custom slots never misbinds non-albedo textures.
                solidUrpMat.SetTexture("_SpecGlossMap", normalTex);
                solidUrpMat.SetTexture("_ClearCoatMap", normalTex);
                solidUrpMat.SetTexture("_CustomAuxTex", albedoTex);
                Assert.Null(solidUrpMat.ResolveMobileAlbedoTexture());

                // Custom ShaderGraph texture property (e.g. Texture2D_D7D2919C) resolves cleanly and caches.
                mat.SetTexture("Texture2D_D7D2919C", albedoTex);
                Assert.Same(albedoTex, mat.ResolveMobileAlbedoTexture());
                Assert.Same(albedoTex, mat.ResolveMobileAlbedoTexture());

                // Named ShaderGraph albedo slot (`_MainTexture`) beats generic Texture2D_* fallback (invalidates cache).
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
                UnityEngine.Object.DestroyImmediate(solidUrpMat);
                UnityEngine.Object.DestroyImmediate(shader);
                UnityEngine.Object.DestroyImmediate(urpLitShader);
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

                // Control: single-submesh mesh with non-zero BaseVertex must preserve sub.BaseVertex.
                var baseVertMesh = new Mesh();
                baseVertMesh.vertices = new[]
                {
                    Vector3.zero, Vector3.right, Vector3.up,
                    new Vector3(1, 0, 0), new Vector3(2, 0, 0), new Vector3(1, 1, 0)
                };
                baseVertMesh.triangles = new[] { 0, 1, 2 };
                baseVertMesh.m_SubMeshes[0].BaseVertex = 3;
                Renderer.ComputeSubmeshVertexSlice(baseVertMesh, 0, baseVertMesh.vertexCount, 3, out int bvFirst, out int bvSlice, out int bvOffset);
                Assert.Equal(0, bvFirst);
                Assert.Equal(6, bvSlice);
                Assert.Equal(3, bvOffset);
                UnityEngine.Object.DestroyImmediate(baseVertMesh);

                // Control: moved non-null staticBatchRoot + multi-submesh batched renderer uses root's localToWorldMatrix.
                var rootGo = new GameObject("BatchRoot");
                var multiGo = new GameObject("MultiSubBatched");
                var siblingGo = new GameObject("BatchSibling");
                try
                {
                    rootGo.transform.position = new Vector3(4f, 0f, 0f);
                    multiGo.transform.SetParent(rootGo.transform, false);
                    siblingGo.transform.SetParent(rootGo.transform, false);
                    siblingGo.transform.localPosition = new Vector3(2f, 0f, 0f);
                    var multiMesh = new Mesh();
                    multiMesh.vertices = new[]
                    {
                        Vector3.zero, Vector3.right, Vector3.up,
                        Vector3.forward, Vector3.forward + Vector3.right, Vector3.forward + Vector3.up
                    };
                    multiMesh.subMeshCount = 2;
                    multiMesh.SetTriangles(new[] { 0, 1, 2 }, 0);
                    multiMesh.SetTriangles(new[] { 3, 4, 5 }, 1);
                    var mfM = multiGo.AddComponent<MeshFilter>(); mfM.sharedMesh = multiMesh;
                    var mrM = multiGo.AddComponent<MeshRenderer>(); mrM.sharedMaterials = new[] { mat, mat };
                    var mfS = siblingGo.AddComponent<MeshFilter>(); mfS.sharedMesh = MakeTri(0f);
                    var mrS = siblingGo.AddComponent<MeshRenderer>(); mrS.sharedMaterial = mat;
                    StaticBatchingUtility.Combine(new[] { multiGo, siblingGo }, staticBatchRoot: rootGo);
                    rootGo.transform.position = new Vector3(14f, 2f, -1f);
                    mrM.ResolveStaticBatchDraw(mfM.sharedMesh, out var modelM, out int countM, out bool combM);
                    Assert.True(combM);
                    Assert.Equal(2, countM);
                    Assert.Equal(rootGo.transform.localToWorldMatrix, modelM);
                    int mSub0 = mrM.ResolveSubmeshIndex(mfM.sharedMesh, 0, combM);
                    int mSub1 = mrM.ResolveSubmeshIndex(mfM.sharedMesh, 1, combM);
                    Assert.NotEqual(mSub0, mSub1);
                }
                finally
                {
                    UnityEngine.Object.DestroyImmediate(siblingGo);
                    UnityEngine.Object.DestroyImmediate(multiGo);
                    UnityEngine.Object.DestroyImmediate(rootGo);
                }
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

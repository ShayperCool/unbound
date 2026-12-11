using System.Collections.Generic;
using System.Runtime.InteropServices;
using Unbound.Runtime;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Engine")]
    public sealed class Ios3DRenderingTests
    {
        [Fact]
        public void ShaderLab_ClassifiesLit3DAndUnlitShaders()
        {
            var defaultState = default(ShaderPassState);
            Assert.True(ShaderLab.IsLit3DShader("Standard", defaultState, isCanvas: false));
            Assert.True(ShaderLab.IsLit3DShader("Universal Render Pipeline/Lit", defaultState, isCanvas: false));
            Assert.True(ShaderLab.IsLit3DShader("Universal Render Pipeline/Simple Lit", defaultState, isCanvas: false));
            Assert.True(ShaderLab.IsLit3DShader("Mobile/Diffuse", defaultState, isCanvas: false));
            Assert.True(ShaderLab.IsLit3DShader("Legacy Shaders/Bumped Diffuse", defaultState, isCanvas: false));

            Assert.True(ShaderLab.IsLegacyBlinnPhongShader("Mobile/Diffuse"));
            Assert.True(ShaderLab.IsLegacyBlinnPhongShader("Legacy Shaders/Specular"));
            Assert.True(ShaderLab.IsLegacyBlinnPhongShader("Universal Render Pipeline/Simple Lit"));
            Assert.False(ShaderLab.IsLegacyBlinnPhongShader("Standard"));
            Assert.False(ShaderLab.IsLegacyBlinnPhongShader("Universal Render Pipeline/Lit"));

            Assert.False(ShaderLab.IsLit3DShader("UI/Default", defaultState, isCanvas: false));
            Assert.False(ShaderLab.IsLit3DShader("Sprites/Default", defaultState, isCanvas: false));
            Assert.False(ShaderLab.IsLit3DShader("Unlit/Texture", defaultState, isCanvas: false));
            Assert.False(ShaderLab.IsLit3DShader("Universal Render Pipeline/Unlit", defaultState, isCanvas: false));
            Assert.False(ShaderLab.IsLit3DShader("Particles/Standard Unlit", defaultState, isCanvas: false));
            Assert.False(ShaderLab.IsLit3DShader("Spine/Skeleton", defaultState, isCanvas: false));
            Assert.False(ShaderLab.IsLit3DShader("TextMeshPro/Distance Field", defaultState, isCanvas: false));
            Assert.False(ShaderLab.IsLit3DShader("Standard", defaultState, isCanvas: true));

            var customForward = ShaderLab.ParsePassState(@"
                Shader ""Custom/PbrProp"" {
                    SubShader {
                        Pass {
                            Tags { ""LightMode"" = ""UniversalForward"" }
                            HLSLPROGRAM
                            ENDHLSL
                        }
                    }
                }");
            Assert.True(customForward.Parsed);
            Assert.True(customForward.HasSurfaceOrLit);
            Assert.True(ShaderLab.IsLit3DShader("Custom/PbrProp", customForward, isCanvas: false));

            var lightingOff = ShaderLab.ParsePassState(@"
                Shader ""Custom/UnlitQuad"" {
                    SubShader {
                        Pass {
                            Lighting Off
                            CGPROGRAM
                            ENDCG
                        }
                    }
                }");
            Assert.True(lightingOff.LightingOff);
            Assert.False(ShaderLab.IsLit3DShader("Custom/UnlitQuad", lightingOff, isCanvas: false));

            // Control: commented-out LightMode / #pragma surface must NOT classify as lit 3D.
            var commentedOutLit = ShaderLab.ParsePassState(@"
                Shader ""Custom/CommentedUnlit"" {
                    SubShader {
                        // Tags { ""LightMode"" = ""ForwardBase"" }
                        /* #pragma surface surf Standard */
                        Pass {
                            CGPROGRAM
                            // Tags { ""LightMode"" = ""UniversalForward"" }
                            ENDCG
                        }
                    }
                }");
            Assert.False(commentedOutLit.HasSurfaceOrLit);
            Assert.False(ShaderLab.IsLit3DShader("Custom/CommentedUnlit", commentedOutLit, isCanvas: false));
        }

        [Fact]
        public void SkinnedMeshRenderer_SkinBatchAndDrawGeometry_DeformsVerticesAndNormals()
        {
            var root = new GameObject("SkinRoot");
            var bone0Go = new GameObject("Bone0");
            var bone1Go = new GameObject("Bone1");
            bone0Go.transform.SetParent(root.transform, false);
            bone1Go.transform.SetParent(bone0Go.transform, false);
            bone1Go.transform.localPosition = new Vector3(0f, 1f, 0f);

            var mesh = new Mesh
            {
                vertices = new[]
                {
                    new Vector3(-0.5f, 0f, 0f),
                    new Vector3(0.5f, 0f, 0f),
                    new Vector3(0f, 2f, 0f),
                },
                normals = new[]
                {
                    Vector3.forward,
                    Vector3.forward,
                    Vector3.forward,
                },
                uv = new[]
                {
                    new Vector2(0f, 0f),
                    new Vector2(1f, 0f),
                    new Vector2(0.5f, 1f),
                },
                triangles = new[] { 0, 1, 2 },
                boneWeights = new[]
                {
                    new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                    new BoneWeight { boneIndex0 = 0, weight0 = 1f },
                    new BoneWeight { boneIndex0 = 1, weight0 = 1f },
                },
                bindposes = new[]
                {
                    bone0Go.transform.worldToLocalMatrix * root.transform.localToWorldMatrix,
                    bone1Go.transform.worldToLocalMatrix * root.transform.localToWorldMatrix,
                },
            };
            mesh.RecalculateBounds();

            var smr = root.AddComponent<SkinnedMeshRenderer>();
            smr.sharedMesh = mesh;
            smr.bones = new[] { bone0Go.transform, bone1Go.transform };
            smr.rootBone = bone0Go.transform;
            smr.updateWhenOffscreen = true;

            // Rotate upper bone 90 degrees around Z so vertex 2 swings along -X.
            bone1Go.transform.localRotation = Quaternion.Euler(0f, 0f, 90f);

            var batch = new List<SkinnedMeshRenderer> { smr };
            SkinnedMeshRenderer.SkinBatch(CollectionsMarshal.AsSpan(batch));
            var deformed = smr.DrawGeometry(out var drawModel);

            Assert.NotNull(deformed);
            Assert.NotSame(mesh, deformed);
            Assert.Equal(3, deformed.m_Vertices.Length);
            Assert.Equal(3, deformed.m_Normals.Length);

            Vector3 tipWorld = drawModel.MultiplyPoint3x4(deformed.m_Vertices[2]);
            Assert.InRange(tipWorld.x, -1.05f, -0.95f);
            Assert.InRange(tipWorld.y, 0.95f, 1.05f);
            Assert.InRange(tipWorld.z, -0.05f, 0.05f);

            int verBefore = deformed.m_PositionsVersion;

            // Advance skin pass and rotate bone further; verify positions version bumps for dynamic VB upload.
            Time.BeginFrame(1.0 / 60.0);
            SkinnedMeshRenderer.SkinningPass();
            bone1Go.transform.localRotation = Quaternion.Euler(0f, 0f, -90f);
            SkinnedMeshRenderer.SkinBatch(CollectionsMarshal.AsSpan(batch));
            var deformed2 = smr.DrawGeometry(out var drawModel2);
            Vector3 tipWorld2 = drawModel2.MultiplyPoint3x4(deformed2.m_Vertices[2]);
            Assert.InRange(tipWorld2.x, 0.95f, 1.05f);
            Assert.True(deformed2.m_PositionsVersion > verBefore);

            Object.DestroyImmediate(root);
            Object.DestroyImmediate(mesh);
        }
    }
}

using Unbound.Runtime;
using UnityEngine;
using Xunit;

namespace UnityEngine.Tests
{
    [Collection("Engine")]
    public class Android3DRenderingTests
    {
        [Theory]
        [InlineData("Standard", true)]
        [InlineData("Standard (Specular setup)", true)]
        [InlineData("Universal Render Pipeline/Lit", true)]
        [InlineData("Universal Render Pipeline/Simple Lit", true)]
        [InlineData("Universal Render Pipeline/Complex Lit", true)]
        [InlineData("Mobile/Diffuse", true)]
        [InlineData("Mobile/Bumped Specular", true)]
        [InlineData("Legacy Shaders/Diffuse", true)]
        [InlineData("Autodesk Interactive", true)]
        [InlineData("Unlit/Texture", false)]
        [InlineData("Unlit/Color", false)]
        [InlineData("Universal Render Pipeline/Unlit", false)]
        [InlineData("Sprites/Default", false)]
        [InlineData("UI/Default", false)]
        [InlineData("Spine/Skeleton", false)]
        [InlineData("TextMeshPro/Distance Field", false)]
        [InlineData("Particles/Standard Unlit", false)]
        [InlineData("Skybox/Procedural", false)]
        [InlineData("Hidden/InternalErrorShader", false)]
        public void BuiltinShaderClassificationSeparatesLitAndUnlit(string shaderName, bool expectedLit)
        {
            var ps = default(ShaderPassState);
            Assert.Equal(expectedLit, ShaderLab.IsLit3DShader(shaderName, ps, isCanvas: false));
            // Canvas elements always remain unlit even if assigned a 3D shader name.
            Assert.False(ShaderLab.IsLit3DShader(shaderName, ps, isCanvas: true));
        }

        [Fact]
        public void ParsedShaderLabDetectsSurfaceAndForwardLightModes()
        {
            var surfaceState = ShaderLab.ParsePassState(@"
                Shader ""Custom/SurfaceLit"" {
                    SubShader {
                        CGPROGRAM
                        #pragma surface surf Standard fullforwardshadows
                        ENDCG
                    }
                }");
            Assert.True(surfaceState.HasSurfaceOrLit);
            Assert.True(ShaderLab.IsLit3DShader("Custom/SurfaceLit", surfaceState, isCanvas: false));

            var urpForward = ShaderLab.ParsePassState(@"
                Shader ""Custom/UrpForward"" {
                    SubShader {
                        Pass {
                            Tags { ""LightMode"" = ""UniversalForward"" }
                        }
                    }
                }");
            Assert.True(urpForward.HasSurfaceOrLit);
            Assert.True(ShaderLab.IsLit3DShader("Custom/UrpForward", urpForward, isCanvas: false));

            var lightingOff = ShaderLab.ParsePassState(@"
                Shader ""Custom/UnlitQuad"" {
                    SubShader {
                        Lighting Off
                        Pass {
                            Tags { ""LightMode"" = ""ForwardBase"" }
                        }
                    }
                }");
            Assert.True(lightingOff.LightingOff);
            Assert.False(ShaderLab.IsLit3DShader("Custom/UnlitQuad", lightingOff, isCanvas: false));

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
        public void LegacyBlinnPhongClassifierMatchesMobileAndLegacyShaders()
        {
            Assert.True(ShaderLab.IsLegacyBlinnPhongShader("Mobile/Diffuse"));
            Assert.True(ShaderLab.IsLegacyBlinnPhongShader("Legacy Shaders/Bumped Specular"));
            Assert.True(ShaderLab.IsLegacyBlinnPhongShader("Universal Render Pipeline/Simple Lit"));
            Assert.False(ShaderLab.IsLegacyBlinnPhongShader("Standard"));
            Assert.False(ShaderLab.IsLegacyBlinnPhongShader("Universal Render Pipeline/Lit"));
        }

        [Fact]
        public void SkinnedMeshRendererDrawGeometryDeformsVerticesAndNormalsWhenBoneRotates()
        {
            var root = new GameObject("SkinnedRoot");
            var bone0 = new GameObject("Bone0");
            var bone1 = new GameObject("Bone1");
            try
            {
                bone0.transform.SetParent(root.transform, false);
                bone1.transform.SetParent(bone0.transform, false);
                bone1.transform.localPosition = new Vector3(0f, 1f, 0f);

                var mesh = new Mesh
                {
                    vertices = new[]
                    {
                        new Vector3(0f, 0f, 0f),
                        new Vector3(1f, 0f, 0f),
                        new Vector3(0f, 2f, 0f),
                    },
                    normals = new[]
                    {
                        Vector3.forward,
                        Vector3.forward,
                        Vector3.right,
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
                        bone0.transform.worldToLocalMatrix * root.transform.localToWorldMatrix,
                        bone1.transform.worldToLocalMatrix * root.transform.localToWorldMatrix,
                    },
                };

                var smr = root.AddComponent<SkinnedMeshRenderer>();
                smr.sharedMesh = mesh;
                smr.bones = new[] { bone0.transform, bone1.transform };
                smr.rootBone = bone0.transform;
                smr.updateWhenOffscreen = true;

                // Rotate upper bone 90 degrees around Z so vertex 2 swings from (0, 2, 0) to (-1, 1, 0)
                // and its normal rotates from +X (1,0,0) to +Y (0,1,0).
                bone1.transform.localRotation = Quaternion.Euler(0f, 0f, 90f);

                var deformed = smr.DrawGeometry(out var drawModel);
                Assert.NotNull(deformed);
                Assert.NotSame(mesh, deformed);
                Assert.Equal(Matrix4x4.identity, drawModel);

                var v2 = deformed.vertices[2];
                Assert.InRange(v2.x, -1.01f, -0.99f);
                Assert.InRange(v2.y, 0.99f, 1.01f);
                Assert.InRange(v2.z, -0.01f, 0.01f);

                var n2 = deformed.normals[2];
                Assert.InRange(n2.x, -0.02f, 0.02f);
                Assert.InRange(n2.y, 0.98f, 1.02f);
                Assert.InRange(n2.z, -0.02f, 0.02f);
            }
            finally
            {
                Object.DestroyImmediate(root);
            }
        }
    }
}

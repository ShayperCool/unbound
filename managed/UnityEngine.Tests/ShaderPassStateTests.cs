using Unbound.Runtime;
using Xunit;

namespace UnityEngine.Tests
{
    public class ShaderPassStateTests
    {
        [Fact]
        public void DepthMask_ParsesZTestAlwaysZWriteOnColorMaskZero()
        {
            const string src = """
                Shader "Custom/DepthMask"
                {
                    SubShader
                    {
                        Tags { "Queue"="Geometry-1" }
                        ZTest Always
                        ZWrite On
                        ColorMask 0
                        Pass {}
                    }
                }
                """;
            var st = ShaderLab.ParsePassState(src);
            Assert.True(st.Parsed);
            Assert.False(st.HasBlend);
            Assert.True(st.HasZWrite);
            Assert.True(st.ZWrite);
            Assert.Equal((byte)8, st.ZTest); // Always
            Assert.True(st.ColorMaskZero);
        }

        [Fact]
        public void BlendModes_ParseOpaqueAlphaPremulAdditiveMultiplyScreenAndPropertyDriven()
        {
            Assert.Equal((byte)1, ShaderLab.ParsePassState("Shader \"A\" { SubShader { Blend Off Pass {} } }").BlendMode);
            Assert.Equal((byte)0, ShaderLab.ParsePassState("Shader \"A\" { SubShader { Blend SrcAlpha OneMinusSrcAlpha Pass {} } }").BlendMode);
            Assert.Equal((byte)2, ShaderLab.ParsePassState("Shader \"A\" { SubShader { Blend One OneMinusSrcAlpha Pass {} } }").BlendMode);
            Assert.Equal((byte)3, ShaderLab.ParsePassState("Shader \"A\" { SubShader { Blend SrcAlpha One Pass {} } }").BlendMode);
            Assert.Equal((byte)4, ShaderLab.ParsePassState("Shader \"A\" { SubShader { Blend One One Pass {} } }").BlendMode);
            Assert.Equal((byte)5, ShaderLab.ParsePassState("Shader \"A\" { SubShader { Blend DstColor Zero Pass {} } }").BlendMode);
            Assert.Equal((byte)6, ShaderLab.ParsePassState("Shader \"A\" { SubShader { Blend OneMinusDstColor One Pass {} } }").BlendMode);

            var propDriven = ShaderLab.ParsePassState("Shader \"A\" { SubShader { Blend [_SrcBlend] [_DstBlend] Pass {} } }");
            Assert.True(propDriven.HasBlend);
            Assert.True(propDriven.BlendFromProps);
        }

        [Fact]
        public void StencilAndPackedUv_ParseLiteralsAndPropertyReferences()
        {
            const string src = """
                Shader "Custom/UiEffect"
                {
                    SubShader
                    {
                        ZWrite Off
                        Lighting Off
                        Blend SrcAlpha OneMinusSrcAlpha
                        Stencil
                        {
                            Ref 17
                            Comp NotEqual
                            Pass Replace
                        }
                        Pass
                        {
                            CGPROGRAM
                            float2 uv = UnpackToVec2(v.texcoord);
                            ENDCG
                        }
                    }
                }
                """;
            var st = ShaderLab.ParsePassState(src);
            Assert.True(st.Parsed);
            Assert.True(st.HasZWrite);
            Assert.False(st.ZWrite);
            Assert.True(st.LightingOff);
            Assert.True(st.UsesPackedUv);
            Assert.True(st.HasStencil);
            Assert.Equal((byte)17, st.StencilRef);
            Assert.False(st.StencilRefFromProp);
            Assert.Equal((byte)6, st.StencilComp); // NotEqual
            Assert.Equal((byte)2, st.StencilOp);   // Replace

            const string propStencil = """
                Shader "UI/PropStencil"
                {
                    SubShader
                    {
                        Stencil { Ref [_Stencil] Comp [_StencilComp] Pass [_StencilOp] }
                        ColorMask [_ColorMask]
                        Pass {}
                    }
                }
                """;
            var stProp = ShaderLab.ParsePassState(propStencil);
            Assert.True(stProp.HasStencil);
            Assert.True(stProp.StencilRefFromProp);
            Assert.True(stProp.StencilCompFromProp);
            Assert.True(stProp.StencilOpFromProp);
            Assert.True(stProp.ColorMaskFromProp);
        }

        [Fact]
        public void ShortCommentOnlyAndMultiPassShaders_DoNotThrowOrLeakSecondaryPassState()
        {
            // Short / comment-only shader without a SubShader must not throw ArgumentOutOfRangeException.
            var shortSt = ShaderLab.ParsePassState("// hi");
            Assert.True(shortSt.Parsed);
            Assert.False(shortSt.HasBlend);

            // Commented-out CGPROGRAM must not swallow following commands, and ShadowCaster Pass 1
            // must not overwrite Pass 0 ZWrite Off / Blend One OneMinusSrcAlpha.
            const string multiPass = """
                Shader "Custom/SpineLike"
                {
                    SubShader
                    {
                        // CGPROGRAM (commented out)
                        ZWrite Off
                        Blend One OneMinusSrcAlpha
                        Pass
                        {
                            Name "Normal"
                            CGPROGRAM
                            ENDCG
                        }
                        Pass
                        {
                            Name "ShadowCaster"
                            ZWrite On
                            Blend Off
                            ColorMask 0
                        }
                    }
                }
                """;
            var st = ShaderLab.ParsePassState(multiPass);
            Assert.True(st.Parsed);
            Assert.True(st.HasZWrite);
            Assert.False(st.ZWrite);
            Assert.True(st.HasBlend);
            Assert.Equal((byte)2, st.BlendMode); // PremulAlpha from Pass 0
            Assert.False(st.ColorMaskZero);
        }
    }
}

Shader "Probe/DepthRt/SampleDepthCmp"
{
    Properties
    {
        _Ref ("Ref", Float) = 0.5
    }
    SubShader
    {
        Cull Off ZWrite Off ZTest Always
        Pass
        {
            CGPROGRAM
            #pragma vertex vert_img
            #pragma fragment frag
            #pragma target 3.5
            #include "UnityCG.cginc"

            Texture2D _DepthTex;
            SamplerComparisonState sampler_DepthTex;
            float _Ref;

            float4 frag(v2f_img i) : SV_Target
            {
                float d = _DepthTex.SampleCmpLevelZero(sampler_DepthTex, i.uv, _Ref);
                return float4(d, 0, 0, 1);
            }
            ENDCG
        }
    }
}

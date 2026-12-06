Shader "Probe/CompareEq"
{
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
            Texture2D _Shadow;
            SamplerComparisonState sampler_Shadow;
            float _ComputeVal;
            float4 frag(v2f_img i) : SV_Target
            {
                float gfx = _Shadow.SampleCmpLevelZero(sampler_Shadow, float2(0.5, 0.5), 0.5);
                float v = i.uv.x < 0.5 ? gfx : _ComputeVal;
                return float4(v, v, v, 1.0);
            }
            ENDCG
        }
    }
}

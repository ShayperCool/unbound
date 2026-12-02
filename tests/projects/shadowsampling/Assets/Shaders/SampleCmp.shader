Shader "Probe/ShadowSampling/SampleCmp"
{
    Properties { _MainTex ("Main", 2D) = "white" {} }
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
            float4 frag(v2f_img i) : SV_Target
            {
                float v = _Shadow.SampleCmpLevelZero(sampler_Shadow, float2(0.4, 0.5), 0.5);
                return float4(v, 0, 0, 1);
            }
            ENDCG
        }
    }
}

Shader "Probe/ShadowSampling/BlitRaw"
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
            Texture2D _MainTex;
            SamplerState sampler_MainTex;
            float4 frag(v2f_img i) : SV_Target
            {
                float v = _MainTex.Sample(sampler_MainTex, i.uv).r;
                return float4(v, v, v, 1);
            }
            ENDCG
        }
    }
}

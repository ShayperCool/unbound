Shader "Probe/DepthRt/SampleDepthLevel"
{
    Properties
    {
        _Mip ("Mip", Float) = 0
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
            SamplerState sampler_DepthTex;
            float _Mip;

            float4 frag(v2f_img i) : SV_Target
            {
                float d = _DepthTex.SampleLevel(sampler_DepthTex, i.uv, _Mip).r;
                return float4(d, 0, 0, 1);
            }
            ENDCG
        }
    }
}

Shader "Probe/SurfStandardAlphaFade"
{
    Properties { _Color ("Color", Color) = (1,1,1,1) }
    SubShader
    {
        Tags { "Queue"="Transparent" "RenderType"="Transparent" }
        CGPROGRAM
        #pragma surface surf Standard alpha:fade
        #pragma shader_feature_local _ SURF_LOCAL
        #pragma multi_compile _ SURF_GLOBAL
        fixed4 _Color;
        struct Input { float2 uv_MainTex; };
        void surf(Input IN, inout SurfaceOutputStandard o)
        {
            o.Albedo = _Color.rgb;
            o.Metallic = 0;
            o.Smoothness = 0;
            o.Alpha = _Color.a;
        }
        ENDCG
    }
}

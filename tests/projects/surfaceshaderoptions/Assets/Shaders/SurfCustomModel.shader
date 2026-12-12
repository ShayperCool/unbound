Shader "Probe/SurfCustomModel"
{
    Properties { _Color ("Color", Color) = (1,1,1,1) }
    SubShader
    {
        Tags { "RenderType"="Opaque" }
        CGPROGRAM
        #pragma surface surf CustomLit nolightmap noforwardadd
        #pragma shader_feature_local _ SURF_LOCAL
        #pragma multi_compile _ SURF_GLOBAL
        fixed4 _Color;
        struct Input { float2 uv_MainTex; };
        half4 LightingCustomLit(SurfaceOutput s, half3 lightDir, half atten)
        {
            return half4(s.Albedo * max(0, dot(s.Normal, lightDir)) * _LightColor0.rgb * atten, s.Alpha);
        }
        void surf(Input IN, inout SurfaceOutput o)
        {
            o.Albedo = _Color.rgb;
            o.Alpha = _Color.a;
        }
        ENDCG
    }
}

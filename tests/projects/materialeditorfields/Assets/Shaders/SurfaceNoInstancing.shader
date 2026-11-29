Shader "ProbeFields/SurfaceNoInstancing"
{
    Properties { _Color ("Color", Color) = (1,1,1,1) }
    SubShader
    {
        CGPROGRAM
        #pragma surface surf Lambert noinstancing
        struct Input { float2 uv_MainTex; };
        void surf(Input IN, inout SurfaceOutput o) { o.Albedo = 1; }
        ENDCG
    }
}

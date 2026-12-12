Shader "Probe/SurfVertexMod"
{
    Properties { _Color ("Color", Color) = (1,1,1,1) }
    SubShader
    {
        Tags { "RenderType"="Opaque" }
        CGPROGRAM
        #pragma surface surf Lambert vertex:vert
        #pragma shader_feature_local _ SURF_LOCAL
        #pragma multi_compile _ SURF_GLOBAL
        fixed4 _Color;
        struct Input { float2 uv_MainTex; fixed3 vTint; };
        void vert(inout appdata_full v, out Input o)
        {
            UNITY_INITIALIZE_OUTPUT(Input, o);
            o.vTint = fixed3(0, 1, 0);
        }
        void surf(Input IN, inout SurfaceOutput o)
        {
            o.Albedo = _Color.rgb * IN.vTint;
            o.Alpha = _Color.a;
        }
        ENDCG
    }
}

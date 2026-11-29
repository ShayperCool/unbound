Shader "Probe/GraphicsRestEdgeCases"
{
    SubShader
    {
        Tags { "Custom"="D3D" }
        Pass
        {
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
            fixed4 frag() : SV_Target { return fixed4(1,1,1,1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "Custom"="GL" }
        Pass
        {
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #if 0
            #pragma geometry geom
            #endif
            #pragma multi_compile_geometry _ KW_ABSENT_GEOM
            #pragma multi_compile _ KW_LIVE
            #pragma skip_variants STEREO_INSTANCING_ON
            float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
            fixed4 frag() : SV_Target { return fixed4(0,1,0,1); }
            ENDCG
        }
    }
}

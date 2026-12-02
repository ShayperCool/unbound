Shader "Probe/GraphicsRestMixed"
{
    SubShader
    {
        Tags { "Queue"="Geometry+5" "Custom"="MixedSub" }
        Pass
        {
            Name "P0_D3D"
            Tags { "LightMode"="LM0" "PassTag"="T0" }
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile _ KW_MIX_D3D
            float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
            fixed4 frag() : SV_Target { return fixed4(1,0,0,1); }
            ENDCG
        }
        Pass
        {
            Name "P1_GL"
            Tags { "LightMode"="LM1" "PassTag"="T1" }
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile _ KW_MIX_GL1
            float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
            fixed4 frag() : SV_Target { return fixed4(0,1,0,1); }
            ENDCG
        }
        Pass
        {
            Name "P2_EXCL"
            Tags { "LightMode"="LM2" "PassTag"="T2" }
            CGPROGRAM
            #pragma exclude_renderers glcore vulkan
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile _ KW_MIX_EXCL
            float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
            fixed4 frag() : SV_Target { return fixed4(0,0,1,1); }
            ENDCG
        }
        Pass
        {
            Name "P3_GL"
            Tags { "LightMode"="LM3" "PassTag"="T3" }
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile _ KW_MIX_GL2
            float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
            fixed4 frag() : SV_Target { return fixed4(1,1,0,1); }
            ENDCG
        }
    }
}

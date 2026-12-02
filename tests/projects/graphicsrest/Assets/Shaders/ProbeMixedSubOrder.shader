Shader "Probe/GraphicsRestMixedSubOrder"
{
    SubShader
    {
        Tags { "Custom"="Sub0D3D" }
        Pass
        {
            Name "S0_D3D"
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile _ KW_SO_D3D
            float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
            fixed4 frag() : SV_Target { return fixed4(1,0,1,1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "Queue"="Geometry+9" "Custom"="Sub1Mixed" }
        Pass
        {
            Name "S1_DROP"
            Tags { "LightMode"="LM_DROP" }
            CGPROGRAM
            #pragma only_renderers d3d11
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile _ KW_SO_DROP
            float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
            fixed4 frag() : SV_Target { return fixed4(1,1,1,1); }
            ENDCG
        }
        Pass
        {
            Name "S1_KEEP"
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile _ KW_SO_KEEP
            float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
            fixed4 frag() : SV_Target { return fixed4(0,0,0,1); }
            ENDCG
        }
    }
}

Shader "Probe/GraphicsRestUnmatchedRP"
{
    SubShader
    {
        Tags { "RenderPipeline"="NonExistentPipeline" "RenderType"="Opaque" "CustomRP"="RP0" }
        LOD 200
        Pass
        {
            Name "RP_PASS"
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
            fixed4 frag() : SV_Target { return fixed4(1,1,0,1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "RenderType"="Opaque" "CustomRP"="Builtin1" }
        LOD 150
        Pass
        {
            Name "BUILTIN_PASS"
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
            fixed4 frag() : SV_Target { return fixed4(0,1,1,1); }
            ENDCG
        }
    }
}

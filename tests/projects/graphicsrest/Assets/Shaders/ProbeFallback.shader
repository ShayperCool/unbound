Shader "Probe/GraphicsRestFallback"
{
    Properties
    {
        _Color ("Color", Color) = (1,1,1,1)
    }
    SubShader
    {
        Tags { "RenderType"="Opaque" "Queue"="Geometry" "FallbackTag"="FallVal" }
        LOD 50
        Pass
        {
            Name "FALLBACK_PASS"
            Tags { "LightMode"="ForwardBase" }
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile _ KW_FALLBACK
            float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
            fixed4 frag() : SV_Target { return fixed4(1,1,1,1); }
            ENDCG
        }
    }
}

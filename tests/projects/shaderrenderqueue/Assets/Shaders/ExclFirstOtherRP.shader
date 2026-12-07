Shader "Probe/RQ/ExclFirstOtherRP" {
    SubShader { Tags { "Queue"="Transparent" } Pass { CGPROGRAM
    #pragma only_renderers d3d11
    #pragma vertex v
    #pragma fragment f
    float4 v(float4 p:POSITION):SV_POSITION { return p; }
    float4 f():SV_Target { return 1; }
    ENDCG } }
    SubShader { Tags { "RenderPipeline"="OtherRP" "Queue"="Overlay" } Pass { CGPROGRAM
    #pragma vertex v
    #pragma fragment f
    float4 v(float4 p:POSITION):SV_POSITION { return p; }
    float4 f():SV_Target { return 1; }
    ENDCG } }
    Fallback Off
}

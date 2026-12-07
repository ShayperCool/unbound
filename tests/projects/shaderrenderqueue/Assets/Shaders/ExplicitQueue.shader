Shader "Probe/RQ/ExplicitQueue" {
    SubShader { Tags { "Queue"="Transparent" } Pass { CGPROGRAM
    #pragma vertex v
    #pragma fragment f
    float4 v(float4 p:POSITION):SV_POSITION { return p; }
    float4 f():SV_Target { return 1; }
    ENDCG } }
}

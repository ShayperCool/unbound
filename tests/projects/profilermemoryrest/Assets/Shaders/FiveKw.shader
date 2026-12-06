Shader "Hidden/ProfilerRest/FiveKw"
{
    Properties { _F ("F", Float) = 1.0 }
    SubShader
    {
        Pass
        {
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma multi_compile _ _KW1
            #pragma multi_compile _ _KW2
            #pragma multi_compile _ _KW3
            #pragma multi_compile _ _KW4
            #pragma multi_compile _ _KW5
            float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
            float4 frag() : SV_Target { return 1; }
            ENDCG
        }
    }
}

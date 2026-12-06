Shader "Hidden/ProfilerRest/Rich"
{
    Properties
    {
        _F ("F", Float) = 1.0
        _I ("I", Integer) = 2
        _C ("C", Color) = (1, 0, 0, 1)
        _V ("V", Vector) = (1, 2, 3, 4)
        _T ("T", 2D) = "white" {}
    }
    SubShader
    {
        Pass
        {
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma shader_feature _FEAT_A _FEAT_B
            #pragma multi_compile _ _MC_X
            float4 vert(float4 p : POSITION) : SV_POSITION { return p; }
            float4 frag() : SV_Target { return 1; }
            ENDCG
        }
    }
}

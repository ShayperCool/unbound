Shader "ProbeFields/ProceduralOnly"
{
    Properties { _Color ("Color", Color) = (1,1,1,1) }
    SubShader
    {
        Pass
        {
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma instancing_options procedural:Setup
            void Setup() {}
            float4 vert(float4 v : POSITION) : SV_POSITION { return v; }
            fixed4 frag() : SV_Target { return 1; }
            ENDCG
        }
    }
}

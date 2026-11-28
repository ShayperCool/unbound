Shader "Hidden/Probe/CustomHidden"
{
    Properties
    {
        _ProbeTint ("Tint", Color) = (0.25, 0.5, 0.75, 1)
    }
    SubShader
    {
        Pass
        {
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            struct v2f { float4 pos : SV_POSITION; };
            v2f vert(float4 v : POSITION) { v2f o; o.pos = v; return o; }
            fixed4 frag(v2f i) : SV_Target { return fixed4(0.25, 0.5, 0.75, 1); }
            ENDCG
        }
    }
}

Shader "Probe/GeomTess/GeomInvalid"
{
    SubShader
    {
        Pass
        {
            Cull Off ZTest Always ZWrite Off
            CGPROGRAM
            #pragma target 4.0
            #pragma vertex vert
            #pragma geometry geom
            #pragma fragment frag
            #include "UnityCG.cginc"

            struct v2g { float4 pos : SV_POSITION; };
            v2g vert(float4 v : POSITION) { v2g o; o.pos = UnityObjectToClipPos(v); return o; }

            [maxvertexcount(3)]
            void geom(triangle v2g input[3], inout TriangleStream<v2g> stream)
            {
                undefined_symbol_error_here(input[0]);
            }

            fixed4 frag(v2g i) : SV_Target { return fixed4(0, 1, 0, 1); }
            ENDCG
        }
    }
}

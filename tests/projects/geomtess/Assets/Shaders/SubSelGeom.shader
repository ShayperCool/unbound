Shader "Probe/GeomTess/SubSelGeom"
{
    SubShader
    {
        Tags { "SubId"="geom" }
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
                for (int i = 0; i < 3; i++) stream.Append(input[i]);
            }
            fixed4 frag(v2g i) : SV_Target { return fixed4(0.2, 0.8, 0.4, 1); }
            ENDCG
        }
    }
    SubShader
    {
        Tags { "SubId"="fallback" }
        Pass
        {
            Cull Off ZTest Always ZWrite Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 vert(float4 v : POSITION) : SV_POSITION { return UnityObjectToClipPos(v); }
            fixed4 frag() : SV_Target { return fixed4(0.9, 0.1, 0.1, 1); }
            ENDCG
        }
    }
}

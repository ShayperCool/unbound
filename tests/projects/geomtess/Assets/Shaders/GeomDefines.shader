Shader "Probe/GeomTess/GeomDefines"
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
            struct g2f { float4 pos : SV_POSITION; float4 col : COLOR0; };

            v2g vert(float4 v : POSITION)
            {
                v2g o;
                o.pos = UnityObjectToClipPos(v);
                return o;
            }

            [maxvertexcount(3)]
            void geom(triangle v2g input[3], inout TriangleStream<g2f> stream)
            {
                float r = SHADER_TARGET / 255.0;
                float g = 0.0;
                #ifdef SHADER_STAGE_GEOMETRY
                g += 100.0 / 255.0;
                #endif
                #ifdef SHADER_AVAILABLE_GEOMETRY
                g += 50.0 / 255.0;
                #endif
                float b = SHADER_TARGET_AVAILABLE / 255.0;
                for (int i = 0; i < 3; i++)
                {
                    g2f o;
                    o.pos = input[i].pos;
                    o.col = float4(r, g, b, 1.0);
                    stream.Append(o);
                }
            }

            fixed4 frag(g2f i) : SV_Target { return i.col; }
            ENDCG
        }
    }
}

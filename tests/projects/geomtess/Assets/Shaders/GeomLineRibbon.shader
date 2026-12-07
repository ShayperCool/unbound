Shader "Probe/GeomTess/GeomLineRibbon"
{
    Properties
    {
        _HalfWidth ("HalfWidth", Float) = 4.0
    }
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

            float _HalfWidth;

            struct v2g { float4 pos : POSITION; };
            struct g2f { float4 pos : SV_POSITION; float4 col : COLOR0; };

            v2g vert(float4 v : POSITION)
            {
                v2g o;
                o.pos = v;
                return o;
            }

            [maxvertexcount(4)]
            void geom(line v2g input[2], inout TriangleStream<g2f> stream)
            {
                float2 p0 = input[0].pos.xy;
                float2 p1 = input[1].pos.xy;
                float2 d = normalize(p1 - p0);
                float2 n = float2(-d.y, d.x) * _HalfWidth;
                float2 verts[4] = { p0 - n, p0 + n, p1 - n, p1 + n };
                for (int i = 0; i < 4; i++)
                {
                    g2f o;
                    o.pos = UnityObjectToClipPos(float4(verts[i], 0, 1));
                    o.col = float4(0, 1, 1, 1);
                    stream.Append(o);
                }
            }

            fixed4 frag(g2f i) : SV_Target { return i.col; }
            ENDCG
        }
    }
}

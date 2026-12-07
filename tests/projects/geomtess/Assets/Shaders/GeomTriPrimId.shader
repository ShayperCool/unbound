Shader "Probe/GeomTess/GeomTriPrimId"
{
    Properties
    {
        _DiscardPrim0 ("DiscardPrim0", Float) = 0.0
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

            float _DiscardPrim0;

            struct v2g { float4 pos : SV_POSITION; };
            struct g2f { float4 pos : SV_POSITION; float4 col : COLOR0; };

            v2g vert(float4 v : POSITION)
            {
                v2g o;
                o.pos = UnityObjectToClipPos(v);
                return o;
            }

            [maxvertexcount(3)]
            void geom(triangle v2g input[3], uint pid : SV_PrimitiveID, inout TriangleStream<g2f> stream)
            {
                float fid = (float)pid;
                if (_DiscardPrim0 > 0.5 && fid < 0.5)
                    return;
                float4 col = (fid < 0.5) ? float4(1, 0, 0, 1) : float4(0, 0, 1, 1);
                for (int i = 0; i < 3; i++)
                {
                    g2f o;
                    o.pos = input[i].pos;
                    o.col = col;
                    stream.Append(o);
                }
            }

            fixed4 frag(g2f i) : SV_Target { return i.col; }
            ENDCG
        }
    }
}

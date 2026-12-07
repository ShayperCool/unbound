Shader "Probe/GeomTess/TessQuad"
{
    Properties
    {
        _TessFactor ("TessFactor", Float) = 1.0
        _Bulge ("Bulge", Float) = 0.0
    }
    SubShader
    {
        Pass
        {
            Cull Off ZTest Always ZWrite Off
            CGPROGRAM
            #pragma target 4.6
            #pragma vertex vert
            #pragma hull hull
            #pragma domain domain
            #pragma fragment frag
            #include "UnityCG.cginc"

            float _TessFactor;
            float _Bulge;

            struct CP { float4 vertex : INTERNALTESSPOS; };
            struct Factors { float edge[4] : SV_TessFactor; float inside[2] : SV_InsideTessFactor; };
            struct d2f { float4 pos : SV_POSITION; float4 col : COLOR0; };

            CP vert(float4 v : POSITION) { CP o; o.vertex = v; return o; }

            Factors patchConst(InputPatch<CP, 4> p)
            {
                Factors f;
                f.edge[0] = _TessFactor;
                f.edge[1] = _TessFactor;
                f.edge[2] = _TessFactor;
                f.edge[3] = _TessFactor;
                f.inside[0] = _TessFactor;
                f.inside[1] = _TessFactor;
                return f;
            }

            [domain("quad")]
            [partitioning("integer")]
            [outputtopology("triangle_cw")]
            [patchconstantfunc("patchConst")]
            [outputcontrolpoints(4)]
            CP hull(InputPatch<CP, 4> p, uint id : SV_OutputControlPointID)
            {
                return p[id];
            }

            [domain("quad")]
            d2f domain(Factors f, OutputPatch<CP, 4> p, float2 uv : SV_DomainLocation)
            {
                float4 bot = lerp(p[0].vertex, p[1].vertex, uv.x);
                float4 top = lerp(p[3].vertex, p[2].vertex, uv.x);
                float4 pos = lerp(bot, top, uv.y);
                // Arch the top edge upward when tessellated
                pos.y += sin(uv.x * 3.14159265) * uv.y * _Bulge;
                d2f o;
                o.pos = UnityObjectToClipPos(pos);
                o.col = float4(uv.x, uv.y, 0.5, 1.0);
                return o;
            }

            fixed4 frag(d2f i) : SV_Target { return i.col; }
            ENDCG
        }
    }
}

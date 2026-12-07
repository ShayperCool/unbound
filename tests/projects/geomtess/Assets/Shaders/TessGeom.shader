Shader "Probe/GeomTess/TessGeom"
{
    Properties
    {
        _TessFactor ("TessFactor", Float) = 2.0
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
            #pragma geometry geom
            #pragma fragment frag
            #include "UnityCG.cginc"

            float _TessFactor;

            struct CP { float4 vertex : INTERNALTESSPOS; };
            struct Factors { float edge[3] : SV_TessFactor; float inside : SV_InsideTessFactor; };
            struct d2g { float4 pos : POSITION; };
            struct g2f { float4 pos : SV_POSITION; float4 col : COLOR0; };

            CP vert(float4 v : POSITION) { CP o; o.vertex = v; return o; }

            Factors patchConst(InputPatch<CP, 3> p)
            {
                Factors f;
                f.edge[0] = _TessFactor; f.edge[1] = _TessFactor; f.edge[2] = _TessFactor;
                f.inside = _TessFactor;
                return f;
            }

            [domain("tri")][partitioning("integer")][outputtopology("triangle_cw")][patchconstantfunc("patchConst")][outputcontrolpoints(3)]
            CP hull(InputPatch<CP, 3> p, uint id : SV_OutputControlPointID) { return p[id]; }

            [domain("tri")]
            d2g domain(Factors f, OutputPatch<CP, 3> p, float3 b : SV_DomainLocation)
            {
                d2g o;
                o.pos = p[0].vertex * b.x + p[1].vertex * b.y + p[2].vertex * b.z;
                return o;
            }

            [maxvertexcount(3)]
            void geom(triangle d2g input[3], uint pid : SV_PrimitiveID, inout TriangleStream<g2f> stream)
            {
                float4 center = (input[0].pos + input[1].pos + input[2].pos) / 3.0;
                float4 col = float4(0.2 + 0.15 * float(pid % 5), 0.7, 0.9 - 0.15 * float(pid % 5), 1.0);
                for (int i = 0; i < 3; i++)
                {
                    g2f o;
                    float4 shrunk = lerp(center, input[i].pos, 0.7);
                    o.pos = UnityObjectToClipPos(shrunk);
                    o.col = col;
                    stream.Append(o);
                }
            }

            fixed4 frag(g2f i) : SV_Target { return i.col; }
            ENDCG
        }
    }
}

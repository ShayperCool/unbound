Shader "Probe/GeomTess/TessTriCCW"
{
    Properties
    {
        _CullMode ("CullMode", Float) = 2.0
    }
    SubShader
    {
        Pass
        {
            Cull [_CullMode]
            ZTest Always ZWrite Off
            CGPROGRAM
            #pragma target 4.6
            #pragma vertex vert
            #pragma hull hull
            #pragma domain domain
            #pragma fragment frag
            #include "UnityCG.cginc"

            struct CP { float4 vertex : INTERNALTESSPOS; };
            struct Factors { float edge[3] : SV_TessFactor; float inside : SV_InsideTessFactor; };
            struct d2f { float4 pos : SV_POSITION; };

            CP vert(float4 v : POSITION) { CP o; o.vertex = v; return o; }

            Factors patchConst(InputPatch<CP, 3> p)
            {
                Factors f;
                f.edge[0] = 2.0; f.edge[1] = 2.0; f.edge[2] = 2.0; f.inside = 2.0;
                return f;
            }

            [domain("tri")]
            [partitioning("integer")]
            [outputtopology("triangle_ccw")]
            [patchconstantfunc("patchConst")]
            [outputcontrolpoints(3)]
            CP hull(InputPatch<CP, 3> p, uint id : SV_OutputControlPointID) { return p[id]; }

            [domain("tri")]
            d2f domain(Factors f, OutputPatch<CP, 3> p, float3 b : SV_DomainLocation)
            {
                d2f o;
                o.pos = UnityObjectToClipPos(p[0].vertex * b.x + p[1].vertex * b.y + p[2].vertex * b.z);
                return o;
            }

            fixed4 frag(d2f i) : SV_Target { return fixed4(0, 1, 0, 1); }
            ENDCG
        }
    }
}

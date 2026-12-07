Shader "Probe/GeomTess/SubSelTess"
{
    SubShader
    {
        Tags { "SubId"="tess" }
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
            struct CP { float4 vertex : INTERNALTESSPOS; };
            struct Factors { float edge[3] : SV_TessFactor; float inside : SV_InsideTessFactor; };
            struct d2f { float4 pos : SV_POSITION; };
            CP vert(float4 v : POSITION) { CP o; o.vertex = v; return o; }
            Factors patchConst(InputPatch<CP, 3> p) { Factors f; f.edge[0] = f.edge[1] = f.edge[2] = 1; f.inside = 1; return f; }
            [domain("tri")][partitioning("integer")][outputtopology("triangle_cw")][patchconstantfunc("patchConst")][outputcontrolpoints(3)]
            CP hull(InputPatch<CP, 3> p, uint id : SV_OutputControlPointID) { return p[id]; }
            [domain("tri")]
            d2f domain(Factors f, OutputPatch<CP, 3> p, float3 b : SV_DomainLocation)
            {
                d2f o;
                o.pos = UnityObjectToClipPos(p[0].vertex * b.x + p[1].vertex * b.y + p[2].vertex * b.z);
                return o;
            }
            fixed4 frag(d2f i) : SV_Target { return fixed4(0.4, 0.2, 0.8, 1); }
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

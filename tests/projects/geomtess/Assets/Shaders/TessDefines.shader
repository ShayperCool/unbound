Shader "Probe/GeomTess/TessDefines"
{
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

            struct CP { float4 vertex : INTERNALTESSPOS; float flags : TEXCOORD0; };
            struct Factors { float edge[3] : SV_TessFactor; float inside : SV_InsideTessFactor; };
            struct d2f { float4 pos : SV_POSITION; float4 col : COLOR0; };

            CP vert(float4 v : POSITION) { CP o; o.vertex = v; o.flags = 0; return o; }

            Factors patchConst(InputPatch<CP, 3> p)
            {
                Factors f;
                f.edge[0] = 1; f.edge[1] = 1; f.edge[2] = 1; f.inside = 1;
                return f;
            }

            [domain("tri")][partitioning("integer")][outputtopology("triangle_cw")][patchconstantfunc("patchConst")][outputcontrolpoints(3)]
            CP hull(InputPatch<CP, 3> p, uint id : SV_OutputControlPointID)
            {
                CP o = p[id];
                float f = 0.0;
                #ifdef SHADER_STAGE_HULL
                f += 100.0;
                #endif
                #ifdef SHADER_AVAILABLE_TESSELLATION
                f += 50.0;
                #endif
                o.flags = f;
                return o;
            }

            [domain("tri")]
            d2f domain(Factors f, OutputPatch<CP, 3> p, float3 b : SV_DomainLocation)
            {
                d2f o;
                o.pos = UnityObjectToClipPos(p[0].vertex * b.x + p[1].vertex * b.y + p[2].vertex * b.z);
                float r = SHADER_TARGET / 255.0;
                float g = p[0].flags / 255.0;
                float bb = 0.0;
                #ifdef SHADER_STAGE_DOMAIN
                bb += 100.0 / 255.0;
                #endif
                #ifdef SHADER_AVAILABLE_TESSELLATION
                bb += 50.0 / 255.0;
                #endif
                o.col = float4(r, g, bb, 1.0);
                return o;
            }

            fixed4 frag(d2f i) : SV_Target { return i.col; }
            ENDCG
        }
    }
}

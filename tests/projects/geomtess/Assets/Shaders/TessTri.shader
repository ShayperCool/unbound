Shader "Probe/GeomTess/TessTri"
{
    Properties
    {
        _TessFactor ("TessFactor", Float) = 1.0
        _Bulge ("Bulge", Float) = 0.0
        _CullMode ("CullMode", Float) = 0.0
        _DispTex ("DispTex", 2D) = "white" {}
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

            float _TessFactor;
            float _Bulge;
            sampler2D _DispTex;

            struct CP { float4 vertex : INTERNALTESSPOS; float2 uv : TEXCOORD0; };
            struct Factors { float edge[3] : SV_TessFactor; float inside : SV_InsideTessFactor; };
            struct d2f { float4 pos : SV_POSITION; float4 col : COLOR0; };

            CP vert(float4 v : POSITION, float2 uv : TEXCOORD0)
            {
                CP o;
                o.vertex = v;
                o.uv = uv;
                return o;
            }

            Factors patchConst(InputPatch<CP, 3> p)
            {
                Factors f;
                f.edge[0] = _TessFactor;
                f.edge[1] = _TessFactor;
                f.edge[2] = _TessFactor;
                f.inside = _TessFactor;
                return f;
            }

            [domain("tri")]
            [partitioning("integer")]
            [outputtopology("triangle_cw")]
            [patchconstantfunc("patchConst")]
            [outputcontrolpoints(3)]
            CP hull(InputPatch<CP, 3> p, uint id : SV_OutputControlPointID)
            {
                return p[id];
            }

            [domain("tri")]
            d2f domain(Factors f, OutputPatch<CP, 3> p, float3 b : SV_DomainLocation)
            {
                float4 pos = p[0].vertex * b.x + p[1].vertex * b.y + p[2].vertex * b.z;
                float2 uv = p[0].uv * b.x + p[1].uv * b.y + p[2].uv * b.z;
                float4 texCol = tex2Dlod(_DispTex, float4(uv, 0, 0));
                // Push midpoint of edge b.z == 0 (between p[0] and p[1]) outward in +Y
                float edgeBulge = 4.0 * b.x * b.y * (1.0 - b.z);
                pos.y += edgeBulge * _Bulge * texCol.r;
                d2f o;
                o.pos = UnityObjectToClipPos(pos);
                o.col = float4(b.x, b.y, texCol.b, 1.0);
                return o;
            }

            fixed4 frag(d2f i) : SV_Target { return i.col; }
            ENDCG
        }
    }
}

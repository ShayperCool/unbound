Shader "Probe/GeomTess/GeomPointQuad"
{
    Properties
    {
        _HalfSize ("HalfSize", Float) = 4.0
        _DataTex ("DataTex", 2D) = "white" {}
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

            float _HalfSize;
            sampler2D _DataTex;
            StructuredBuffer<float4> _Colors;

            struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
            struct v2g { float4 pos : POSITION; float2 uv : TEXCOORD0; };
            struct g2f { float4 pos : SV_POSITION; float4 col : COLOR0; };

            v2g vert(appdata v)
            {
                v2g o;
                o.pos = v.vertex;
                o.uv = v.uv;
                return o;
            }

            [maxvertexcount(4)]
            void geom(point v2g input[1], uint pid : SV_PrimitiveID, inout TriangleStream<g2f> stream)
            {
                float4 c = input[0].pos;
                float4 texCol = tex2Dlod(_DataTex, float4(input[0].uv, 0, 0));
                float4 bufCol = _Colors[pid];
                float4 col = float4(bufCol.r, texCol.g, bufCol.b, 1.0);
                float h = _HalfSize;
                float2 offsets[4] = {
                    float2(-h, -h),
                    float2( h, -h),
                    float2(-h,  h),
                    float2( h,  h)
                };
                for (int i = 0; i < 4; i++)
                {
                    g2f o;
                    float4 p = float4(c.xy + offsets[i], c.z, 1.0);
                    o.pos = UnityObjectToClipPos(p);
                    o.col = col;
                    stream.Append(o);
                }
                stream.RestartStrip();
            }

            fixed4 frag(g2f i) : SV_Target { return i.col; }
            ENDCG
        }
    }
}

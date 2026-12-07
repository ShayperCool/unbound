Shader "Probe/GeomTess/GeomProcedural"
{
    Properties
    {
        _HalfSize ("HalfSize", Float) = 4.0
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

            struct v2g { float4 pos : POSITION; float4 col : COLOR0; };
            struct g2f { float4 pos : SV_POSITION; float4 col : COLOR0; };

            v2g vert(uint vid : SV_VertexID)
            {
                v2g o;
                o.pos = (vid == 0) ? float4(16.0, 32.0, 0.0, 1.0) : float4(48.0, 32.0, 0.0, 1.0);
                o.col = (vid == 0) ? float4(1, 0.25, 0, 1) : float4(0, 0.5, 1, 1);
                return o;
            }

            [maxvertexcount(4)]
            void geom(point v2g input[1], inout TriangleStream<g2f> stream)
            {
                float4 c = input[0].pos;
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
                    o.pos = UnityObjectToClipPos(float4(c.xy + offsets[i], 0.0, 1.0));
                    o.col = input[0].col;
                    stream.Append(o);
                }
            }

            fixed4 frag(g2f i) : SV_Target { return i.col; }
            ENDCG
        }
    }
}

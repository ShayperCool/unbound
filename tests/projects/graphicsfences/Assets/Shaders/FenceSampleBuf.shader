Shader "UnboundProbe/FenceSampleBuf"
{
    SubShader
    {
        Pass
        {
            ZTest Always Cull Off ZWrite Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma target 4.5
            #include "UnityCG.cginc"
            StructuredBuffer<uint> _InBuf;
            struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
            v2f vert(uint id : SV_VertexID)
            {
                v2f o;
                float2 p = float2((id << 1) & 2, id & 2);
                o.pos = float4(p * 2.0 - 1.0, 0.0, 1.0);
                o.uv = p;
                return o;
            }
            fixed4 frag(v2f i) : SV_Target
            {
                uint idx = min(15u, (uint)(i.uv.x * 16.0));
                uint v = _InBuf[idx];
                float r = ((v >> 8) & 255u) / 255.0;
                float g = (v & 255u) / 255.0;
                return fixed4(r, g, idx / 255.0, 1.0);
            }
            ENDCG
        }
    }
}

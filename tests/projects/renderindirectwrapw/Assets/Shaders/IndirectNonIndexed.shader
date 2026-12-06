Shader "Probe/RenderIndirectWrapW/IndirectNonIndexed"
{
    SubShader
    {
        Pass
        {
            Cull Off ZWrite Off ZTest Always
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma target 4.5
            #define UNITY_INDIRECT_DRAW_ARGS IndirectDrawArgs
            #include "UnityCG.cginc"
            #include "UnityIndirect.cginc"

            float _RawMode;

            struct v2f
            {
                float4 pos : SV_POSITION;
                float4 color : COLOR0;
            };

            v2f vert(uint v : SV_VertexID, uint inst : SV_InstanceID)
            {
                InitIndirectDrawArgs(0);
                uint cmd = GetCommandID(0);
                uint vid = GetIndirectVertexID(v);
                uint vidBase = GetIndirectVertexID_Base(v);
                uint iid = GetIndirectInstanceID(inst);
                uint iidBase = GetIndirectInstanceID_Base(inst);
                uint k = (_RawMode > 0.5) ? (v % 6u) : (vid % 6u);
                float2 corner = float2(
                    (k == 1u || k == 2u || k == 4u) ? 1.0 : 0.0,
                    (k == 2u || k == 4u || k == 5u) ? 1.0 : 0.0);

                v2f o;
                if (_RawMode > 0.5)
                {
                    uint cellX = (cmd * 2u + (inst % 2u)) % 8u;
                    uint cellY = (inst / 2u) % 8u;
                    float3 p = float3(float2(cellX, cellY) + corner, 0.0);
                    o.pos = mul(UNITY_MATRIX_VP, float4(p, 1.0));
                    uint vBase = v - (v % 6u);
                    o.color = float4(
                        (10u + cmd * 20u) / 255.0,
                        (10u + vBase * 5u) / 255.0,
                        (10u + inst * 20u) / 255.0,
                        (10u + GetIndirectInstanceCount() * 20u) / 255.0);
                }
                else
                {
                    uint cellX = (cmd * 2u + (iid % 2u)) % 8u;
                    uint cellY = (iid / 2u) % 8u;
                    float3 p = float3(float2(cellX, cellY) + corner, 0.0);
                    o.pos = mul(UNITY_MATRIX_VP, float4(p, 1.0));
                    uint startV = vidBase - vid;
                    o.color = float4(
                        (10u + cmd * 20u) / 255.0,
                        (10u + startV * 5u) / 255.0,
                        (10u + iid * 20u + iidBase) / 255.0,
                        1.0);
                }
                return o;
            }

            float4 frag(v2f i) : SV_Target { return i.color; }
            ENDCG
        }
    }
}

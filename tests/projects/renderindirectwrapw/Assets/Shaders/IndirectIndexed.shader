Shader "Probe/RenderIndirectWrapW/IndirectIndexed"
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
            #define UNITY_INDIRECT_DRAW_ARGS IndirectDrawIndexedArgs
            #include "UnityCG.cginc"
            #include "UnityIndirect.cginc"

            StructuredBuffer<float4> _Verts;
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
                uint iid = GetIndirectInstanceID(inst);
                uint iidBase = GetIndirectInstanceID_Base(inst);
                float4 vert = _Verts[vid];
                uint group = (uint)round(vert.z);

                v2f o;
                if (_RawMode > 0.5)
                {
                    uint cellX = (cmd * 2u + (inst % 2u)) % 8u;
                    uint cellY = (group + (inst / 2u) * 2u) % 8u;
                    float3 p = float3(float2(cellX, cellY) + vert.xy, 0.0);
                    o.pos = mul(UNITY_MATRIX_VP, float4(p, 1.0));
                    o.color = float4(
                        (10u + cmd * 20u) / 255.0,
                        (10u + group * 40u) / 255.0,
                        (10u + inst * 20u) / 255.0,
                        1.0);
                }
                else
                {
                    uint cellX = (cmd * 2u + (iid % 2u)) % 8u;
                    uint cellY = (group + (iid / 2u) * 2u) % 8u;
                    float3 p = float3(float2(cellX, cellY) + vert.xy, 0.0);
                    o.pos = mul(UNITY_MATRIX_VP, float4(p, 1.0));
                    o.color = float4(
                        (10u + cmd * 20u) / 255.0,
                        (10u + group * 40u) / 255.0,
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

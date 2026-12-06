Shader "Probe/RenderIndirectWrapW/IndirectMesh"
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

            float _RawMode;

            struct appdata
            {
                float4 vertex : POSITION;
                float4 color : COLOR;
            };

            struct v2f
            {
                float4 pos : SV_POSITION;
                float4 color : COLOR0;
            };

            v2f vert(appdata v, uint inst : SV_InstanceID)
            {
                InitIndirectDrawArgs(0);
                uint cmd = GetCommandID(0);
                uint iid = GetIndirectInstanceID(inst);
                uint iidBase = GetIndirectInstanceID_Base(inst);

                v2f o;
                if (_RawMode > 1.5)
                {
                    float3 p = float3(v.vertex.xy, 0.0);
                    o.pos = mul(UNITY_MATRIX_VP, float4(p, 1.0));
                    o.color = float4(
                        saturate((unity_ObjectToWorld._m03 + 10.0) / 255.0),
                        saturate((unity_ObjectToWorld._m13 + 10.0) / 255.0),
                        saturate((unity_ObjectToWorld._m23 + 10.0) / 255.0),
                        1.0);
                }
                else if (_RawMode > 0.5)
                {
                    float3 p = v.vertex.xyz;
                    p.x += (float)((cmd * 2u + (inst % 2u)) % 8u);
                    p.y += (float)(((inst / 2u) % 3u) * 2u);
                    o.pos = mul(UNITY_MATRIX_VP, float4(p, 1.0));
                    o.color = float4(
                        v.color.r,
                        (10u + cmd * 30u) / 255.0,
                        (10u + inst * 20u) / 255.0,
                        1.0);
                }
                else
                {
                    float3 p = v.vertex.xyz;
                    p.x += (float)((cmd * 2u + (iid % 2u)) % 8u);
                    p.y += (float)((iid / 2u) * 3u);
                    o.pos = mul(UNITY_MATRIX_VP, float4(p, 1.0));
                    o.color = float4(
                        v.color.r,
                        (10u + cmd * 30u + iid * 10u) / 255.0,
                        (10u + iidBase * 20u) / 255.0,
                        1.0);
                }
                return o;
            }

            float4 frag(v2f i) : SV_Target { return i.color; }
            ENDCG
        }
    }
}

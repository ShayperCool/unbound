Shader "Probe/InstanceMultiplier/ProceduralId"
{
    Properties
    {
        _Tag ("Tag", Float) = 1
    }
    SubShader
    {
        Pass
        {
            Cull Off ZWrite Off ZTest Always
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma target 4.5

            float _Tag;

            struct v2f
            {
                float4 pos : SV_POSITION;
                float4 color : TEXCOORD0;
            };

            v2f vert(uint vid : SV_VertexID, uint inst : SV_InstanceID)
            {
                uint k = vid % 6u;
                float vx = (k == 1u || k == 2u || k == 4u) ? 1.0 : 0.0;
                float vy = (k == 2u || k == 4u || k == 5u) ? 1.0 : 0.0;
                v2f o;
                o.pos = float4(-1.0 + 0.125 * (float)inst + 0.125 * vx, -1.0 + 2.0 * vy, 0.5, 1.0);
                o.color = float4(((float)inst + 1.0) / 16.0, 1.0 / 16.0, _Tag / 16.0, 1.0);
                return o;
            }

            float4 frag(v2f i) : SV_Target { return i.color; }
            ENDCG
        }

        Pass
        {
            Cull Off ZWrite Off ZTest Always
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma target 4.5

            float _Tag;

            struct v2f
            {
                float4 pos : SV_POSITION;
                float4 color : TEXCOORD0;
            };

            v2f vert(uint vid : SV_VertexID, uint inst : SV_InstanceID)
            {
                uint k = vid % 6u;
                float vx = (k == 1u || k == 2u || k == 4u) ? 1.0 : 0.0;
                float vy = (k == 2u || k == 4u || k == 5u) ? 1.0 : 0.0;
                float col = 8.0 + (float)inst;
                v2f o;
                o.pos = float4(-1.0 + 0.125 * col + 0.125 * vx, -1.0 + 2.0 * vy, 0.5, 1.0);
                o.color = float4(((float)inst + 1.0) / 16.0, 2.0 / 16.0, _Tag / 16.0, 1.0);
                return o;
            }

            float4 frag(v2f i) : SV_Target { return i.color; }
            ENDCG
        }
    }
}

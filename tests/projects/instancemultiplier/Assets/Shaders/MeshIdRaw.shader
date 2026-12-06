Shader "Probe/InstanceMultiplier/MeshIdRaw"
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
            #include "UnityCG.cginc"

            float _Tag;

            struct appdata
            {
                float4 vertex : POSITION;
            };

            struct v2f
            {
                float4 pos : SV_POSITION;
                float4 color : TEXCOORD0;
            };

            v2f vert(appdata v, uint inst : SV_InstanceID)
            {
                v2f o;
                o.pos = float4(-1.0 + 0.125 * (float)inst + 0.125 * v.vertex.x, -1.0 + 2.0 * v.vertex.y, 0.5, 1.0);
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
            #include "UnityCG.cginc"

            float _Tag;

            struct appdata
            {
                float4 vertex : POSITION;
            };

            struct v2f
            {
                float4 pos : SV_POSITION;
                float4 color : TEXCOORD0;
            };

            v2f vert(appdata v, uint inst : SV_InstanceID)
            {
                v2f o;
                float col = 8.0 + (float)inst;
                o.pos = float4(-1.0 + 0.125 * col + 0.125 * v.vertex.x, -1.0 + 2.0 * v.vertex.y, 0.5, 1.0);
                o.color = float4(((float)inst + 1.0) / 16.0, 2.0 / 16.0, _Tag / 16.0, 1.0);
                return o;
            }

            float4 frag(v2f i) : SV_Target { return i.color; }
            ENDCG
        }
    }
}

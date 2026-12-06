Shader "Probe/RenderIndirectWrapW/MeshPrimitives"
{
    Properties
    {
        _Tag ("Tag", Float) = 0
        _Mode ("Mode", Float) = 0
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
            float _Mode;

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
                v2f o;
                if (_Mode > 0.5)
                {
                    float3 p = float3(v.vertex.xy, 0.0);
                    o.pos = mul(UNITY_MATRIX_VP, float4(p, 1.0));
                    o.color = float4(
                        saturate((unity_ObjectToWorld._m03 + 10.0) / 255.0),
                        saturate((unity_ObjectToWorld._m13 + 10.0) / 255.0),
                        saturate((unity_ObjectToWorld._m23 + 10.0) / 255.0),
                        1.0);
                }
                else
                {
                    float3 p = v.vertex.xyz;
                    p.x += (float)(inst % 8u);
                    p.y += (float)((inst / 8u) * 2u);
                    o.pos = mul(UNITY_MATRIX_VP, float4(p, 1.0));
                    o.color = float4(v.color.r, ((float)inst + 1.0) * 32.0 / 255.0, _Tag / 255.0, 1.0);
                }
                return o;
            }

            float4 frag(v2f i) : SV_Target { return i.color; }
            ENDCG
        }
    }
}

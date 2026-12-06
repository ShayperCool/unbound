Shader "Probe/InstanceMultiplier/BlitId"
{
    Properties
    {
        _MainTex ("MainTex", 2D) = "white" {}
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

            struct appdata
            {
                float4 vertex : POSITION;
                float2 uv : TEXCOORD0;
            };

            struct v2f
            {
                float4 pos : SV_POSITION;
                float4 color : TEXCOORD0;
            };

            v2f vert(appdata v, uint inst : SV_InstanceID)
            {
                v2f o;
                o.pos = float4(-1.0 + 0.125 * (float)inst + 0.125 * v.uv.x, -1.0 + 2.0 * v.uv.y, 0.5, 1.0);
                o.color = float4(((float)inst + 1.0) / 16.0, 1.0 / 16.0, _Tag / 16.0, 1.0);
                return o;
            }

            float4 frag(v2f i) : SV_Target { return i.color; }
            ENDCG
        }
    }
}

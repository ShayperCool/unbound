Shader "Probe/DepthRt/WriteDepthPattern"
{
    Properties
    {
        _D0 ("D0", Float) = 0.2
        _D1 ("D1", Float) = 0.4
        _D2 ("D2", Float) = 0.6
        _D3 ("D3", Float) = 0.8
        _Col ("Col", Color) = (0.2, 0.6, 0.8, 1)
    }
    SubShader
    {
        Cull Off ZWrite On ZTest Always
        Pass
        {
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #pragma target 4.5
            #include "UnityCG.cginc"

            float _D0;
            float _D1;
            float _D2;
            float _D3;
            float4 _Col;

            struct v2f
            {
                float4 pos : SV_POSITION;
                float2 uv : TEXCOORD0;
            };

            v2f vert(uint vid : SV_VertexID)
            {
                v2f o;
                float2 uv = float2((vid << 1) & 2, vid & 2);
                o.uv = uv;
                o.pos = float4(uv * 2.0 - 1.0, 0.5, 1.0);
                #if UNITY_UV_STARTS_AT_TOP
                o.pos.y = -o.pos.y;
                #endif
                return o;
            }

            float4 frag(v2f i, out float depth : SV_Depth) : SV_Target
            {
                bool right = i.uv.x >= 0.5;
                bool top = i.uv.y >= 0.5;
                depth = top ? (right ? _D3 : _D2) : (right ? _D1 : _D0);
                return _Col;
            }
            ENDCG
        }
        Pass
        {
            CGPROGRAM
            #pragma vertex vert_blit
            #pragma fragment frag_blit
            #pragma target 4.5
            #include "UnityCG.cginc"

            float _D0;
            float _D1;
            float _D2;
            float _D3;
            float4 _Col;

            struct v2f_blit
            {
                float4 pos : SV_POSITION;
                float2 uv : TEXCOORD0;
            };

            v2f_blit vert_blit(appdata_img v)
            {
                v2f_blit o;
                o.pos = UnityObjectToClipPos(v.vertex);
                o.uv = v.texcoord;
                return o;
            }

            float4 frag_blit(v2f_blit i, out float depth : SV_Depth) : SV_Target
            {
                bool right = i.uv.x >= 0.5;
                bool top = i.uv.y >= 0.5;
                depth = top ? (right ? _D3 : _D2) : (right ? _D1 : _D0);
                return _Col;
            }
            ENDCG
        }
    }
}

Shader "Hidden/GfxTexMultiTap"
{
    Properties
    {
        _MainTex ("Texture", 2D) = "white" {}
        _Mode ("Mode", Float) = 0
        _Tint ("Tint", Color) = (1, 1, 1, 1)
    }
    SubShader
    {
        Cull Off ZWrite Off ZTest Always
        Pass
        {
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"

            sampler2D _MainTex;
            float _Mode;
            float4 _Tint;

            struct appdata
            {
                float4 vertex : POSITION;
                float2 uv0 : TEXCOORD0;
                float2 uv1 : TEXCOORD1;
                float2 uv2 : TEXCOORD2;
                float2 uv3 : TEXCOORD3;
            };

            struct v2f
            {
                float4 pos : SV_POSITION;
                float2 uv0 : TEXCOORD0;
                float2 uv1 : TEXCOORD1;
                float2 uv2 : TEXCOORD2;
                float2 uv3 : TEXCOORD3;
            };

            v2f vert(appdata v)
            {
                v2f o;
                o.pos = UnityObjectToClipPos(v.vertex);
                o.uv0 = v.uv0;
                o.uv1 = v.uv1;
                o.uv2 = v.uv2;
                o.uv3 = v.uv3;
                return o;
            }

            float4 frag(v2f i) : SV_Target
            {
                if (_Mode > 0.5 && _Mode < 1.5)
                    return float4(i.uv0.x, i.uv0.y, i.uv1.x, i.uv1.y);
                if (_Mode > 1.5 && _Mode < 2.5)
                    return float4(i.uv2.x, i.uv2.y, i.uv3.x, i.uv3.y);
                if (_Mode > 2.5 && _Mode < 3.5)
                {
                    float4 c0 = tex2D(_MainTex, i.uv0);
                    float4 c1 = tex2D(_MainTex, i.uv1);
                    float4 c2 = tex2D(_MainTex, i.uv2);
                    float4 c3 = tex2D(_MainTex, i.uv3);
                    return 0.25 * (c0 + c1 + c2 + c3);
                }
                return tex2D(_MainTex, i.uv0) * _Tint;
            }
            ENDCG
        }
        Pass
        {
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"

            sampler2D _MainTex;

            struct appdata
            {
                float4 vertex : POSITION;
                float2 uv : TEXCOORD0;
            };

            struct v2f
            {
                float4 pos : SV_POSITION;
                float2 uv : TEXCOORD0;
            };

            v2f vert(appdata v)
            {
                v2f o;
                o.pos = UnityObjectToClipPos(v.vertex);
                o.uv = v.uv;
                return o;
            }

            float4 frag(v2f i) : SV_Target
            {
                float4 c = tex2D(_MainTex, i.uv);
                return float4(1.0 - c.r, c.g, 1.0 - c.b, 1.0);
            }
            ENDCG
        }
    }
}

Shader "Hidden/RenderParamsMotionBuiltin"
{
    Properties
    {
        _Color ("Color", Color) = (1, 1, 1, 1)
        _ShowLayer ("Show Layer", Float) = 0
    }
    SubShader
    {
        Tags { "RenderType" = "Opaque" "Queue" = "Geometry" }

        Pass
        {
            ZTest LEqual
            ZWrite On
            Cull Off
            CGPROGRAM
            #pragma target 3.5
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            float4 _Color;
            float _ShowLayer;
            struct appdata { float4 vertex : POSITION; };
            struct v2f { float4 pos : SV_POSITION; };
            v2f vert(appdata v) { v2f o; o.pos = UnityObjectToClipPos(v.vertex); return o; }
            float4 frag(v2f i) : SV_Target
            {
                if (_ShowLayer > 0.5)
                {
                    uint mask = asuint(unity_RenderingLayer.x);
                    return float4(
                        (float)(mask & 0xFFu),
                        (float)((mask >> 8u) & 0xFFu),
                        (float)((mask >> 16u) & 0xFFu),
                        1.0);
                }
                return _Color;
            }
            ENDCG
        }

        Pass
        {
            Tags { "LightMode" = "ShadowCaster" }
            ZWrite On
            ZTest LEqual
            Cull Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            struct appdata { float4 vertex : POSITION; };
            struct v2f { float4 pos : SV_POSITION; };
            v2f vert(appdata v) { v2f o; o.pos = UnityObjectToClipPos(v.vertex); return o; }
            float4 frag(v2f i) : SV_Target { return 0; }
            ENDCG
        }
    }
}

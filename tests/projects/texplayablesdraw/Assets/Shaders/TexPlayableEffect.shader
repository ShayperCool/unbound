Shader "Hidden/TexPlayableEffect"
{
    Properties
    {
        _MainTex ("Main", 2D) = "black" {}
        _SecondTex ("Second", 2D) = "black" {}
        _Tint ("Tint", Color) = (1, 1, 1, 1)
    }
    SubShader
    {
        Cull Off ZWrite Off ZTest Always
        // Pass 0: multiplies _MainTex by _Tint (keeps alpha = _MainTex.a)
        Pass
        {
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            sampler2D _MainTex;
            fixed4 _Tint;
            struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
            struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
            v2f vert(appdata v) { v2f o; o.pos = UnityObjectToClipPos(v.vertex); o.uv = v.uv; return o; }
            fixed4 frag(v2f i) : SV_Target
            {
                fixed4 c = tex2D(_MainTex, i.uv);
                return fixed4(c.rgb * _Tint.rgb, c.a);
            }
            ENDCG
        }
        // Pass 1: combines 0.5 * _MainTex + 0.5 * _SecondTex (or swaps RGB if _SecondTex is black)
        Pass
        {
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"
            sampler2D _MainTex;
            sampler2D _SecondTex;
            struct appdata { float4 vertex : POSITION; float2 uv : TEXCOORD0; };
            struct v2f { float4 pos : SV_POSITION; float2 uv : TEXCOORD0; };
            v2f vert(appdata v) { v2f o; o.pos = UnityObjectToClipPos(v.vertex); o.uv = v.uv; return o; }
            fixed4 frag(v2f i) : SV_Target
            {
                fixed4 a = tex2D(_MainTex, i.uv);
                fixed4 b = tex2D(_SecondTex, i.uv);
                return fixed4(a.r * 0.5 + b.r * 0.5, a.g * 0.5 + b.g * 0.5, a.b * 0.5 + b.b * 0.5, 1.0);
            }
            ENDCG
        }
    }
}

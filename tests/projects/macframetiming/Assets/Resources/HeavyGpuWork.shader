Shader "Hidden/MacFrameTimingHeavyGpu"
{
    SubShader
    {
        Pass
        {
            ZTest Always Cull Off ZWrite Off
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"

            int _Iterations;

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

            fixed4 frag(v2f i) : SV_Target
            {
                float4 acc = float4(i.uv.x, i.uv.y, 0.25, 1.0);
                [loop]
                for (int k = 0; k < _Iterations; k++)
                {
                    acc = sin(acc * 1.13 + float4(0.1, 0.2, 0.3, 0.4)) * cos(acc.yzwx * 0.97 + 0.05);
                }
                return acc * 0.5 + 0.5;
            }
            ENDCG
        }
    }
}

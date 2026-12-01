Shader "Hidden/InspectPerObjectLight"
{
    SubShader
    {
        Pass
        {
            Tags { "LightMode" = "SRPDefaultUnlit" }
            Cull Off ZWrite Off ZTest Always
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"

            float4 unity_LightData;
            float4 unity_LightIndices[2];
            int _Mode;

            struct appdata { float4 vertex : POSITION; };
            struct v2f { float4 pos : SV_POSITION; };

            v2f vert(appdata v)
            {
                v2f o;
                o.pos = UnityObjectToClipPos(v.vertex);
                return o;
            }

            float4 frag(v2f i) : SV_Target
            {
                if (_Mode == 0)
                    return unity_LightData;
                if (_Mode == 1)
                    return unity_LightIndices[0];
                return unity_LightIndices[1];
            }
            ENDCG
        }
    }
}

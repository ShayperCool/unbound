/* block comment before uppercase SHADER keyword */
SHADER "Probe/FallbackTarget"
{
    SUBSHADER
    {
        PASS
        {
            CGPROGRAM
            #pragma vertex vert
            #pragma fragment frag
            #include "UnityCG.cginc"

            struct v2f { float4 pos : SV_POSITION; };

            v2f vert(appdata_base v)
            {
                v2f o;
                o.pos = UnityObjectToClipPos(v.vertex);
                return o;
            }

            float4 frag(v2f i) : SV_Target
            {
                return float4(0.125, 0.25, 0.5, 1.0);
            }
            ENDCG
        }
    }
}
